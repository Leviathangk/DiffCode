import SwiftUI

/// Which row sits at the top of the tree's viewport. Kept outside the panel's own state so that
/// scrolling re-renders the one-line path bar and nothing else.
@MainActor
@Observable
final class TreeScrollState {
    var topIndex = 0
}

/// The project's files as a tree, in the sidebar under the project list, or as a tab of the list (#167). Built to stay
/// readable in a narrow column: single-child directory chains share a row, indentation tightens as the tree gets deeper,
/// folders are a chevron and a name with no second icon, and a path bar says where the top row lives.
struct FileTreePanel: View {
    @Bindable var project: Project
    @Environment(AppStore.self) private var store
    @State private var scroll = TreeScrollState()
    @State private var kept = Kept<Project.TreeRowsKey, [TreeRow]>()

    static let rowHeight: CGFloat = 22

    var body: some View {
        let _ = store.detailsArrived // the details column's numbers arrived: draw again with them
        let rows = kept.value(for: project.treeRowsKey) { project.treeRows() }
        let filtering = isFiltering
        let indent = Self.indent(for: rows, width: store.treeWidth)
        let guide = filtering ? nil : activeGuide(in: rows)
        let onScreen = store.viewer.request.flatMap { $0.root == project.url ? TreeRow.fileID($0.path) : nil }
        let only = project.onlyFolder
        VStack(spacing: 0) {
            HStack(spacing: 1) {
                FilterField(text: $project.treeFilter, placeholder: L("Filter files", "筛选文件"), trailingPadding: 4)
                    .help(L("Filter files — or click in the tree and just type", "筛选文件 — 也可以点一下文件树后直接打字"))
                Group {
                    // Size, write time and last commit beside each file's name.
                    IconButton(symbol: "list.bullet.rectangle", help: L("File Details", "文件详情"),
                               isActive: store.settings.treeFileDetails, size: 12) { store.toggleFileDetails() }
                        .contextMenu {
                            Toggle(L("Show File Details", "显示文件详情"), isOn: Binding(
                                get: { store.settings.treeFileDetails },
                                set: { _ in store.toggleFileDetails() }))
                        }
                    IconButton(symbol: "eye", help: L("Show Ignored Files", "显示被忽略的文件"),
                               isActive: store.settings.showIgnoredFiles, size: 12) { store.toggleIgnoredFiles() }
                    IconButton(symbol: "scope", help: store.tip(L("Select Opened File", "定位当前文件"), "nav.locate"),
                               isActive: store.settings.followFile, size: 12) { store.locateInTree() }
                        .contextMenu {
                            Toggle(L("Always Select Opened File", "始终定位打开的文件"), isOn: Binding(
                                get: { store.settings.followFile },
                                set: { store.settings.followFile = $0; store.settings.save() }))
                        }
                    // Its own picture: the arrows pointing in were the one that takes a maximized terminal back. Dimmed
                    // where a click would change nothing: every folder shown closed, or the filter's matches showing
                    // (they leave out what is open).
                    IconButton(symbol: "arrow.down.and.line.horizontal.and.arrow.up", help: L("Collapse All", "全部折叠"), size: 11,
                               isEnabled: !filtering && rows.contains { $0.isDirectory && $0.isExpanded }) {
                        project.treeExpanded.removeAll()
                    }
                }
                .padding(.top, 6) // level with the field, which sits lower in its own padding
            }
            .padding(.trailing, 6)
            if project.treeIndex == nil {
                Spacer()
                if project.isLoadingTree { ProgressView().controlSize(.small) }
                Spacer()
            } else {
                if !filtering, !rows.isEmpty || only != nil {
                    // In the list, the strip under its tabs has the ✕.
                    TreePathBar(rows: rows, scroll: scroll, rootName: project.name, only: only,
                                onClear: store.settings.treeInList ? nil : { store.showWholeRepository(project) }) { row in
                        project.treeSelectedID = row.id
                        project.treeRevealToken += 1
                    }
                }
                if rows.isEmpty {
                    if let only, !filtering {
                        // Another branch may not have it.
                        EmptyListState(symbol: "folder", title: L("This folder is not here now", "现在没有这个文件夹"),
                                       detail: L("\(only) may be on another branch, or moved or deleted.", "\(only) 可能在别的分支上，或者已经移走、删除。"))
                    } else {
                        EmptyListState(symbol: filtering ? "line.3.horizontal.decrease.circle" : "folder",
                                       title: filtering ? L("No files match", "没有匹配的文件") : L("No files", "没有文件"), detail: "")
                    }
                } else {
                // Rows the user picks open in the viewer; rows selected from code (locating a file) only move the highlight.
                KeyboardList(rows: rows,
                             selection: Binding(get: { project.treeSelectedID }, set: { id in
                                 project.treeSelectedID = id
                                 // Picking several (#124) only picks; the viewer stays as it is.
                                 if project.treeSelectedIDs.count < 2 { store.treeSelectionChanged(project) }
                             }),
                             multiSelection: $project.treeSelectedIDs,
                             focusToken: store.treeFocusToken, name: KeyboardListName.tree,
                             rowHeight: Self.rowHeight,
                             onKey: { event, row in handleKey(event, row, rows) },
                             onClick: { row in if row.isDirectory { toggle(row) } },
                             onDoubleClick: { row in if !row.isDirectory { open(row, keep: true) } },
                             revealToken: project.treeRevealToken,
                             onScroll: { offset in
                                 let index = max(0, Int((offset - 4) / UI.s(Self.rowHeight)))
                                 if scroll.topIndex != index { scroll.topIndex = index }
                             },
                             menu: { row in
                                 let targets = FileTree.targets(row, picked: project.treeSelectedIDs, in: rows)
                                 return targets.count > 1 ? menu(of: targets) : menu(row)
                             },
                             // ⌘C: the Edit menu's Copy reaches this list while it has the keyboard (see `copy(_:)`).
                             onCopy: { store.copyFiles(copiedPaths(), in: project) },
                             dragURLs: { row in
                                 FileTree.outermost(FileTree.targets(row, picked: project.treeSelectedIDs, in: rows))
                                     .map { project.url.appendingPathComponent($0.path) }
                             },
                             drop: ListDrop(outline: { row, urls in
                                 guard !moves(urls, onto: row).isEmpty else { return nil }
                                 let folder = dropFolder(row)
                                 return folder.isEmpty ? "" : TreeRow.directoryID(folder)
                             }, perform: { row, urls in
                                 store.move(moves(urls, onto: row), in: project)
                             })) { row, _, _ in
                    // The filter's matches say the folder they are in, from the one the project is narrowed to.
                    TreeRowView(row: row, indent: indent, directoriesFrom: filtering ? only.map { $0.utf8.count + 1 } ?? 0 : nil,
                                guideLevel: guide.flatMap { row.depth > $0.level && row.path.hasPrefix($0.prefix) ? $0.level : nil },
                                isFlashing: project.treeFlashID == row.id, isOnScreen: row.id == onScreen)
                }
                }
            }
        }
        .onChange(of: project.treeFilter) { old, new in
            project.updateTreeFilter()
            // Leaving the filter: show the chosen file where it lives.
            if new.isEmpty, !old.isEmpty, let id = project.treeSelectedID, id.hasPrefix("f:") {
                project.revealInTree(String(id.dropFirst(2)), flash: false)
            }
        }
        .onAppear { project.loadTree() }
    }

    /// The rows ⌘C copies: every picked row when several are, else the row under the selection.
    private func copiedPaths() -> [String] {
        let rows = kept.value(for: project.treeRowsKey) { project.treeRows() }
        if project.treeSelectedIDs.count > 1 {
            return rows.filter { project.treeSelectedIDs.contains($0.id) }.map(\.path)
        }
        guard let id = project.treeSelectedID, let row = rows.first(where: { $0.id == id }) else { return [] }
        return [row.path]
    }

    private var isFiltering: Bool {
        !project.treeFilter.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// Indentation per level. Deep trees get a tighter step, so names never get pushed out of a narrow panel.
    static func indent(for rows: [TreeRow], width: Double) -> CGFloat {
        let deepest = CGFloat(max(1, rows.reduce(0) { max($0, $1.depth) }))
        return min(UI.s(12), max(5, (CGFloat(width) * 0.3 / deepest).rounded(.down)))
    }

    /// The guide line to accent: the one that runs down from the selected row's parent.
    private func activeGuide(in rows: [TreeRow]) -> (level: Int, prefix: String)? {
        guard let id = project.treeSelectedID, let row = rows.first(where: { $0.id == id }), row.depth > 0 else { return nil }
        return (row.depth - 1, row.parentPath + "/")
    }

    /// Shows a file and hands it the keyboard. A row that a filter selected has not been opened yet. `keep`: a
    /// double-click, which keeps its tab open (#120), unless the app chosen for double-clicks in Settings takes the file.
    private func open(_ row: TreeRow, keep: Bool = false) {
        store.openFromTree(row.path, in: project, keep: keep)
    }

    private func toggle(_ row: TreeRow) {
        guard row.isDirectory else { return }
        if project.treeExpanded.contains(row.path) { project.treeExpanded.remove(row.path) } else { project.treeExpanded.insert(row.path) }
    }

    private func handleKey(_ event: NSEvent, _ row: TreeRow?, _ rows: [TreeRow]) -> Bool {
        let filtering = isFiltering
        switch event.keyCode {
        case 123: // ← close the folder, or step out to the one above
            guard let row, !filtering else { return true }
            if row.isDirectory, row.isExpanded {
                project.treeExpanded.remove(row.path)
            } else if let index = rows.firstIndex(where: { $0.id == row.id }),
                      let parent = rows[..<index].last(where: { $0.depth < row.depth }) {
                project.treeSelectedID = parent.id
            }
            return true
        case 124: // → open the folder, or step into it
            guard let row, row.isDirectory, !filtering else { return true }
            if !row.isExpanded {
                project.treeExpanded.insert(row.path)
            } else if let index = rows.firstIndex(where: { $0.id == row.id }), index + 1 < rows.count {
                project.treeSelectedID = rows[index + 1].id
            }
            return true
        case 36, 76: // ↩
            if let row, row.isDirectory { toggle(row) } else if let row { open(row) }
            return true
        case 53: // Esc: back to one row, then out of the filter
            if project.treeSelectedIDs.count > 1 {
                project.treeSelectedIDs = project.treeSelectedID.map { [$0] } ?? []
                return true
            }
            guard !project.treeFilter.isEmpty else { return false }
            project.treeFilter = ""
            return true
        case 51 where event.modifierFlags.contains(.command), 117: // ⌘⌫ or ⌦ deletes, as in Finder (#81)
            if let row { store.deleteFromTree(FileTree.targets(row, picked: project.treeSelectedIDs, in: rows), in: project) }
            return true
        case 97 where event.modifierFlags.contains(.shift), 120: // ⇧F6 or F2 renames
            if let row, row.change?.kind != .deleted { store.rename(row.path, isDirectory: row.isDirectory, in: project) }
            return true
        case 51: // ⌫ edits the filter while the tree keeps focus
            guard !project.treeFilter.isEmpty else { return false }
            project.treeFilter.removeLast()
            return true
        default:
            // Speed search, as in IntelliJ's trees: typing filters without leaving the list.
            let flags = event.modifierFlags.intersection([.command, .control, .option])
            guard flags.isEmpty, let typed = event.characters, !typed.isEmpty,
                  typed.unicodeScalars.allSatisfy({ CharacterSet.alphanumerics.contains($0) || "._-/".unicodeScalars.contains($0) }) else { return false }
            project.treeFilter += typed
            return true
        }
    }

    /// Rename and Delete, for a file or a folder that is there (#81).
    private func addFileItems(_ row: TreeRow, to menu: NSMenu) {
        let rename = ClosureMenuItem(L("Rename…", "重命名…"), key: String(UnicodeScalar(NSF6FunctionKey)!), modifiers: .shift) {
            store.rename(row.path, isDirectory: row.isDirectory, in: project)
        }
        let delete = ClosureMenuItem(L("Delete…", "删除…"), key: "\u{8}", modifiers: .command) {
            store.deleteFromTree([row], in: project)
        }
        menu.addItem(rename)
        menu.addItem(delete)
    }

    /// Where rows dragged onto `row` go (#81): into it when it is a folder, else into the folder it is in.
    private func dropFolder(_ row: TreeRow) -> String {
        row.isDirectory ? row.path : row.parentPath
    }

    /// The rows of this tree dragged onto `target`, moved into the folder it stands for. A drag onto where it already
    /// is, or of a folder into itself, does nothing.
    private func moves(_ urls: [URL], onto target: TreeRow) -> [TreeMove] {
        let folder = dropFolder(target)
        let rootPath = project.url.standardizedFileURL.path
        return urls.compactMap { url in
            let full = url.standardizedFileURL.path
            guard full.hasPrefix(rootPath + "/") else { return nil }
            let path = String(full.dropFirst(rootPath.count + 1))
            let name = (path as NSString).lastPathComponent
            let destination = folder.isEmpty ? name : folder + "/" + name
            guard destination != path, folder != path, !folder.hasPrefix(path + "/") else { return nil }
            let isDirectory = project.treeIndex.map { !$0.paths.contains(path) } ?? false
            return TreeMove(path: path, destination: destination, isDirectory: isDirectory)
        }
    }

    /// What "Add to .gitignore" would leave out for a row: an untracked file, or a folder that holds nothing but
    /// untracked files; nothing for anything git tracks or already ignores.
    private func ignoreTargets(_ row: TreeRow) -> [(path: String, isDirectory: Bool)] {
        guard !row.isIgnored else { return [] }
        guard row.isDirectory else { return row.change?.kind == .untracked ? [(row.path, false)] : [] }
        guard row.changedBelow > 0, let index = project.treeIndex else { return [] }
        let prefix = row.path + "/"
        let untracked = Set(project.changes.lazy.filter { $0.kind == .untracked }.map(\.path))
        var any = false
        for path in index.listedPaths where path.hasPrefix(prefix) {
            guard untracked.contains(path) else { return [] }
            any = true
        }
        return any ? [(row.path, true)] : []
    }

    /// Whether "Stop Tracking and Add to .gitignore" is offered for a row: a file git tracks, or a folder holding one;
    /// not what git already ignores, nor `.gitignore` itself.
    private func tracksFiles(_ row: TreeRow) -> Bool {
        guard !row.isIgnored, row.path != ".gitignore" else { return false }
        guard row.isDirectory else { return row.change.map { $0.kind != .untracked && $0.kind != .deleted } ?? true }
        guard let index = project.treeIndex else { return false }
        let prefix = row.path + "/"
        // A deleted file is not there to stop tracking: one taken out already is a deletion too.
        let gone = Set(project.changes.lazy.filter { $0.kind == .untracked || $0.kind == .deleted }.map(\.path))
        return index.listedPaths.contains { $0.hasPrefix(prefix) && !gone.contains($0) }
    }

    /// Whether a folder holds a file git knows, so has commits to list: one of only new files has none.
    private func folderHasHistory(_ row: TreeRow) -> Bool {
        guard !row.isIgnored, let index = project.treeIndex else { return false }
        let prefix = row.path + "/"
        let new = Set(project.changes.lazy.filter { $0.kind == .untracked || $0.kind == .added }.map(\.path))
        return index.listedPaths.contains { $0.hasPrefix(prefix) && !new.contains($0) }
    }

    /// The menu of several picked rows (#124).
    private func menu(of rows: [TreeRow]) -> NSMenu {
        let menu = NSMenu()
        let paths = rows.map(\.path)
        store.addCopyFilesItem(to: menu, rows: rows, in: project)
        if let compare = store.compareItem(for: rows, in: project) {
            menu.addItem(compare)
            menu.addItem(.separator())
        }
        if AppEnvironment.hasTerminal {
            menu.addItem(ClosureMenuItem(L("Insert Paths into Terminal", "把路径插入终端")) { store.terminals.insert(paths: paths, in: project) })
            menu.addItem(.separator())
        }
        if rows.contains(where: { $0.change?.kind != .deleted }) {
            menu.addItem(ClosureMenuItem(L("Delete…", "删除…"), key: "\u{8}", modifiers: .command) { store.deleteFromTree(rows, in: project) })
            menu.addItem(.separator())
        }
        store.addCopyPathItems(to: menu, paths: paths, in: project.url)
        return menu
    }

    /// Built on the right-click, by the list's one AppKit view: a SwiftUI `.contextMenu` on every row kept some
    /// 20 KB alive for each row ever shown, and a big tree shows thousands.
    private func menu(_ row: TreeRow) -> NSMenu {
        let url = project.url.appendingPathComponent(row.path)
        let menu = NSMenu()
        func add(_ title: String, _ action: @escaping () -> Void) { menu.addItem(ClosureMenuItem(title, handler: action)) }
        if row.isDirectory {
            add(row.isExpanded ? L("Collapse", "折叠") : L("Expand", "展开")) { toggle(row) }
            add(L("Collapse All", "全部折叠")) { project.treeExpanded.removeAll() }
            let history = folderHasHistory(row)
            let only = row.isIgnored ? nil : store.onlyFolderItem(row.path, in: project)
            if only != nil || history || AppEnvironment.hasTerminal { menu.addItem(.separator()) }
            if let only { menu.addItem(only) }
            if history {
                add(L("Show History", "查看历史")) { store.showFolderHistory(path: row.path, in: project) }
            }
            if AppEnvironment.hasTerminal {
                add(L("Open Terminal Here", "在这里打开终端")) { store.terminals.open(in: project, directory: url) }
            }
            menu.addItem(.separator())
            addFileItems(row, to: menu)
        } else {
            add(L("Open", "打开")) { open(row) }
            store.addCopyFilesItem(to: menu, rows: [row], in: project)
            store.addOpenInEditorItem(to: menu, root: project.url, path: row.path)
            if !row.isIgnored, row.change?.kind != .untracked, row.change?.kind != .added {
                add(L("Show History", "查看历史")) { store.showHistory(path: row.path, in: project) }
            }
            if AppEnvironment.hasTerminal {
                add(L("Insert Path into Terminal", "把路径插入终端")) { store.terminals.insert(path: row.path, in: project) }
            }
            if let change = row.change, AppStore.canRollback(change) {
                menu.addItem(.separator())
                add(L("Rollback…", "回滚…")) { store.rollback([change], in: project) }
            }
            if row.change?.kind != .deleted {
                menu.addItem(.separator())
                addFileItems(row, to: menu)
            }
        }
        let ignore = ignoreTargets(row)
        if !ignore.isEmpty {
            menu.addItem(.separator())
            store.addIgnoreItems(ignore, in: project, to: menu)
        } else if tracksFiles(row) {
            menu.addItem(.separator())
            add(L("Stop Tracking and Add to .gitignore…", "停止跟踪并添加到 .gitignore…")) {
                store.untrack(row.path, isDirectory: row.isDirectory, in: project)
            }
        }
        menu.addItem(.separator())
        if !project.isRemote {
            add(L("Reveal in Finder", "在 Finder 中显示")) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
        }
        store.addCopyPathItems(to: menu, paths: [row.path], in: project.url)
        if AppEnvironment.canOpenEditors && !project.isRemote {
            // The whole project, whichever row was clicked.
            menu.addItem(.separator())
            add(store.openProjectInEditorTitle) { store.openProjectInEditor(project) }
        }
        return menu
    }
}

/// One line that names the folder the top of the list is inside, so a thinly indented tree never loses its place: at the
/// tree's own top the project, or the folder it is narrowed to (`only`), with a ✕ out of that.
private struct TreePathBar: View {
    var rows: [TreeRow]
    var scroll: TreeScrollState
    var rootName: String
    var only: String?
    var onClear: (() -> Void)?
    var onSelect: (TreeRow) -> Void

    var body: some View {
        let enclosing = FileTree.enclosing(rows, at: min(scroll.topIndex, rows.count - 1)).last
        let folder = enclosing?.path ?? only
        HStack(spacing: 5) {
            Image(systemName: folder == nil ? "shippingbox" : "folder")
                .font(.ui(size: 9.5, weight: .medium))
            Text(folder.map { $0.replacingOccurrences(of: "/", with: " › ") } ?? rootName)
                .font(.ui(size: 10.5, weight: .medium))
                .lineLimit(1)
                .truncationMode(.head)
            Spacer(minLength: 0)
            if only != nil, let onClear {
                Button(action: onClear) {
                    Image(systemName: "xmark").font(.ui(size: 8, weight: .bold)).padding(3).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L("Show Whole Repository", "显示整个仓库"))
            }
        }
        .foregroundStyle(only == nil ? Color.difText3 : Color.difAccent)
        .padding(.horizontal, 12)
        .frame(height: UI.s(20))
        .contentShape(Rectangle())
        .onTapGesture { if let enclosing { onSelect(enclosing) } }
        .help(only.map { (folder ?? $0) + "\n" + L("Only \($0)", "只看 \($0)") } ?? folder ?? rootName)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difHairline.opacity(0.7)).frame(height: 1) }
    }
}

private struct TreeRowView: View {
    var row: TreeRow
    var indent: CGFloat
    /// Filtered, a file says the folder it is in, from this place in its path on.
    var directoriesFrom: Int?
    /// The depth of the guide line to draw in the accent colour, if this row is under the selection's parent.
    var guideLevel: Int?
    var isFlashing: Bool
    /// The file the viewer is showing, wherever the selection is.
    var isOnScreen = false

    private static let leading: CGFloat = 8

    var body: some View {
        HStack(spacing: 5) {
            if row.isDirectory {
                Image(systemName: "chevron.right")
                    .font(.ui(size: 8.5, weight: .bold))
                    .foregroundStyle(Color.difText3)
                    .rotationEffect(.degrees(row.isExpanded ? 90 : 0))
                    .frame(width: UI.s(12), height: UI.s(16))
                directoryLabel
                Spacer(minLength: 4)
                if row.changedBelow > 0 {
                    Text("\(row.changedBelow)")
                        .font(.ui(size: 10, weight: .semibold, design: .rounded))
                        .foregroundStyle(Color.status(.modified))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 0.5)
                        .background(Capsule().fill(Color.status(.modified).opacity(0.14)))
                        .help(L("\(row.changedBelow) changed files inside", "里面有 \(row.changedBelow) 个文件有变更"))
                }
            } else {
                FileIcon(path: row.path, size: 11.5)
                    .frame(width: UI.s(12))
                Text(FuzzyHighlight.text(row.name, positions: row.positions, offset: row.path.utf8.count - row.name.utf8.count,
                                              base: row.isIgnored ? Color.difIgnored : Color.status(row.change?.kind), size: 12.5))
                    .font(.ui(size: 12.5, weight: isOnScreen ? .semibold : .regular))
                    .strikethrough(row.change?.kind == .deleted, color: Color.status(.deleted).opacity(0.7))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .layoutPriority(1)
                if let from = directoriesFrom {
                    let directory = String((row.path as NSString).deletingLastPathComponent.utf8.dropFirst(from)) ?? ""
                    if !directory.isEmpty {
                        Text(FuzzyHighlight.text(directory, positions: row.positions, offset: from, base: Color.difText3, size: 11))
                            .font(.ui(size: 11))
                            .lineLimit(1)
                            // Keeps both ends: the module a file belongs to and the folder it sits in.
                            .truncationMode(.middle)
                    }
                }
                Spacer(minLength: 4)
                if let change = row.change {
                    Text(change.kind.letter)
                        .font(.ui(size: 10.5, weight: .bold, design: .rounded))
                        .foregroundStyle(Color.status(change.kind))
                        .frame(width: UI.s(12))
                }
                if let detail = row.detail {
                    TreeDetailColumn(detail: detail)
                }
            }
        }
        .padding(.leading, Self.leading + CGFloat(row.depth) * indent)
        .padding(.trailing, 12)
        .frame(maxHeight: .infinity)
        .background(alignment: .leading) {
            if row.depth > 0 {
                IndentGuides(depth: row.depth, indent: indent, origin: Self.leading + UI.s(12) / 2, active: guideLevel)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(Color.difAccent.opacity(isFlashing ? 0.32 : 0))
                .padding(.horizontal, 6)
                .animation(.easeOut(duration: isFlashing ? 0.12 : 0.6), value: isFlashing)
        )
        .help(row.isIgnored ? row.path + " — " + L("ignored by Git", "已被 Git 忽略") : row.path)
    }

    /// "app/src/main" keeps its last folder at full strength and lets the rest recede. An ignored folder takes the
    /// scheme's colour for ignored files.
    private var directoryLabel: some View {
        let parts = row.name.split(separator: "/", omittingEmptySubsequences: false)
        let lead = parts.count > 1 ? parts.dropLast().joined(separator: "/") + "/" : ""
        return (Text(lead).foregroundStyle(Color.difText3)
                + Text(String(parts.last ?? "")).foregroundStyle(row.isIgnored ? Color.difIgnored : Color.difText))
            .font(.ui(size: 12.5, weight: .medium))
            .lineLimit(1)
            .truncationMode(.head)
    }
}

/// A file's size, write time and last commit, right-aligned beside its name. The first form that fits the row wins —
/// three columns, then the size and the write time, then the size alone — so the name keeps its room and no number is
/// cut in half.
private struct TreeDetailColumn: View {
    var detail: TreeFileDetail

    var body: some View {
        ViewThatFits(in: .horizontal) {
            columns(size: true, modified: true, committed: true)
            columns(size: true, modified: true, committed: false)
            columns(size: true, modified: false, committed: false)
        }
        .font(.ui(size: 10.5))
        .monospacedDigit()
        .lineLimit(1)
        .foregroundStyle(Color.difText3)
        .allowsHitTesting(false)
    }

    private func columns(size: Bool, modified: Bool, committed: Bool) -> some View {
        HStack(spacing: 7) {
            if size { Text(FileDetails.sizeText(detail.size)) }
            if modified { Text(FileDetails.dateText(detail.modified)) }
            if committed, let date = detail.committed {
                Text(FileDetails.dateText(date))
                    .foregroundStyle(Color.difText3.opacity(0.75))
                    .help(L("Last commit", "最后一次提交"))
            }
        }
        .fixedSize()
    }
}

/// Hairlines that run down from each open folder's chevron.
private struct IndentGuides: View {
    var depth: Int
    var indent: CGFloat
    var origin: CGFloat
    var active: Int?

    private struct Lines: Shape {
        var levels: [Int]
        var indent: CGFloat
        var origin: CGFloat

        func path(in rect: CGRect) -> Path {
            var path = Path()
            for level in levels {
                let x = (origin + CGFloat(level) * indent).rounded() + 0.5
                path.move(to: CGPoint(x: x, y: rect.minY))
                path.addLine(to: CGPoint(x: x, y: rect.maxY))
            }
            return path
        }
    }

    var body: some View {
        ZStack {
            Lines(levels: (0..<depth).filter { $0 != active }, indent: indent, origin: origin)
                .stroke(Color.difText3.opacity(0.28), lineWidth: 1)
            if let active, active < depth {
                Lines(levels: [active], indent: indent, origin: origin)
                    .stroke(Color.difAccent.opacity(0.8), lineWidth: 1)
            }
        }
        .allowsHitTesting(false)
    }
}
