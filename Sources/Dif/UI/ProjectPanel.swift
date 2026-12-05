import SwiftUI

/// Middle column: a project's local changes or its commit log.
struct ProjectPanel: View {
    @Bindable var project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(spacing: 0) {
            tabs
            Rectangle().fill(Color.difHairline).frame(height: 1)
            switch project.tab {
            case .changes:
                if project.comparison != nil { ComparisonList(project: project) } else { ChangesList(project: project) }
            case .log: LogPanel(project: project)
            }
        }
        .background(Color.difPanel)
    }

    /// The top row, level with the window's title bar: the two tabs, then the list's own buttons.
    /// The project's name and branch are in the sidebar; they are not repeated here.
    ///
    /// The column can be narrow, and with the sidebar hidden the traffic lights take part of it: rather than
    /// run under them, the row sheds the buttons that have a shortcut elsewhere, least needed first.
    private var tabs: some View {
        ViewThatFits(in: .horizontal) {
            tabRow(buttons: .all)
            tabRow(buttons: .refresh)
            tabRow(buttons: .none)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // With the sidebar hidden this row is under the window's traffic lights.
        .padding(.leading, store.sidebarVisible || store.isFullScreen ? 8 : 78)
        .padding(.trailing, 8)
        .frame(height: store.titlebarHeight)
        .clipped()
        .background(WindowDragArea())
    }

    private enum RowButtons { case all, refresh, none }

    private func tabRow(buttons: RowButtons) -> some View {
        HStack(spacing: 4) {
            TabButton(title: L("Changes", "变更"), count: project.comparison != nil ? project.compareChanges.count : project.changedFiles.count,
                      shortcut: "⌘0", isSelected: project.tab == .changes) {
                store.setTab(.changes)
            }
            TabButton(title: L("Log", "历史"), count: nil, shortcut: "⌘9", isSelected: project.tab == .log) {
                store.setTab(.log)
            }
            Spacer(minLength: 0)
            if buttons == .all, project.tab == .changes, project.comparison == nil {
                let targets = store.selectedChanges(in: project).filter(AppStore.canRollback)
                IconButton(symbol: "arrow.uturn.backward", help: L("Rollback… (⌥⌘Z)", "回滚… (⌥⌘Z)"), size: 11.5) {
                    store.rollback(targets, in: project)
                }
                .disabled(targets.isEmpty)
                .opacity(targets.isEmpty ? 0.35 : 1)
            }
            if buttons != .none {
                // The spinner takes the button's place, so nothing shifts while a refresh runs.
                ZStack {
                    IconButton(symbol: "arrow.clockwise", help: L("Refresh (⌘R)", "刷新 (⌘R)"), size: 11.5) { store.refreshCurrent() }
                        .opacity(project.isRefreshing ? 0 : 1)
                    if project.isRefreshing {
                        ProgressView().controlSize(.small).scaleEffect(0.6).allowsHitTesting(false)
                    }
                }
            }
            if buttons == .all, project.tab == .changes {
                IconButton(symbol: "tray.full", help: L("Stashes…", "Stash 列表…"), size: 11.5) { store.showStashes() }
            }
            if buttons == .all {
                IconButton(symbol: store.settings.flatList ? "list.bullet" : "list.bullet.indent",
                           help: L("Toggle Tree / Flat List", "切换 目录树 / 平铺列表"), size: 12) {
                    store.settings.flatList.toggle()
                    store.settings.save()
                }
            }
        }
    }
}

struct TabButton: View {
    var title: String
    var count: Int?
    var shortcut: String
    var isSelected: Bool
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title).font(.ui(size: 12, weight: isSelected ? .semibold : .medium))
                if let count, count > 0 {
                    Text("\(count)")
                        .font(.ui(size: 10.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(isSelected ? Color.difAccent : Color.difText3)
                }
            }
            .foregroundStyle(isSelected ? Color.difText : Color.difText2)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 9)
            .padding(.vertical, 4)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(isSelected ? Color.difChip : (hovering ? Color.difHover : Color.clear))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("\(title) (\(shortcut))")
    }
}

// MARK: - Local changes

struct ChangesList: View {
    @Bindable var project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        let rows = ChangeTree.rows(changes: project.changes, flat: store.settings.flatList, collapsed: project.collapsed,
                                   filter: project.filter, splitUnversioned: true)
        let ticks = inclusion(for: rows)
        GeometryReader { proxy in
        VStack(spacing: 0) {
            if let operation = project.status.operation {
                OperationBanner(project: project, operation: operation)
            } else if project.status.upstream != nil, project.status.ahead > 0 || project.status.behind > 0 {
                SyncBar(project: project)
            }
            if project.changes.count > 8 || !project.filter.isEmpty {
                FilterField(text: $project.filter, placeholder: L("Filter files", "筛选文件"))
            }
            if let message = project.errorMessage, project.changes.isEmpty {
                EmptyListState(symbol: "exclamationmark.triangle", title: L("Could not read repository", "无法读取仓库"), detail: message)
            } else if project.changes.isEmpty {
                if project.hasLoaded {
                    EmptyListState(symbol: "checkmark.seal", title: L("Working tree clean", "工作区很干净"),
                                   detail: L("Nothing to compare. Press ⌘9 to browse history.", "没有改动。按 ⌘9 查看提交历史。"))
                } else {
                    Spacer()
                }
            } else if rows.isEmpty {
                EmptyListState(symbol: "line.3.horizontal.decrease.circle", title: L("No files match", "没有匹配的文件"), detail: "")
            } else {
                KeyboardList(rows: rows, selection: $project.selectedChangeID, multiSelection: $project.selectedChangeIDs,
                             focusToken: store.listFocusToken,
                             onKey: { event, row in handleKey(event, row, rows) },
                             onDoubleClick: { row in
                                 if row.file != nil { store.focusViewer() } else { toggle(row) }
                             },
                             menu: { row in rowMenu(row) },
                             dragURLs: { row in project.existingURLs(store.editTargets(for: row, in: project)) }) { row, _, _ in
                    ChangeRowView(row: row, showDirectory: store.settings.flatList, inclusion: ticks[row.id],
                                  staging: project.isStaging, onToggleInclusion: { toggleInclusion(row) }) { toggle(row) }
                }
            }
            if !project.changes.isEmpty || project.amend {
                CommitPanel(project: project, columnHeight: proxy.size.height)
            }
        }
        }
        .onChange(of: project.selectedChangeID) { _, _ in store.changeSelectionChanged(project) }
    }

    private func toggle(_ row: ChangeRow) {
        guard row.file == nil else { return }
        if project.collapsed.contains(row.id) { project.collapsed.remove(row.id) } else { project.collapsed.insert(row.id) }
    }

    /// Each row's tick: a file's own, or for a folder or group whether all, some or none of the files under it go in.
    private func inclusion(for rows: [ChangeRow]) -> [String: Inclusion] {
        let visible = store.visibleChanges(in: project)
        var result: [String: Inclusion] = [:]
        for row in rows {
            if let file = row.file {
                result[row.id] = project.inclusion(file)
            } else {
                let ticks = ChangeTree.files(for: [row.id], in: visible).map(project.inclusion)
                result[row.id] = ticks.allSatisfy { $0 == .off } ? .off : (ticks.allSatisfy { $0 == .on } ? .on : .mixed)
            }
        }
        return result
    }

    private func toggleInclusion(_ row: ChangeRow) {
        let files = ChangeTree.files(for: [row.id], in: store.visibleChanges(in: project))
        guard !files.isEmpty else { return }
        // A partly ticked file or folder becomes wholly ticked, as a mixed checkbox does.
        project.setIncluded(!files.allSatisfy { project.inclusion($0) == .on }, files)
    }

    private func handleKey(_ event: NSEvent, _ row: ChangeRow?, _ rows: [ChangeRow]) -> Bool {
        switch event.keyCode {
        case 123: // ← collapse, or move to the parent row
            guard let row else { return true }
            if row.file == nil, row.isExpanded {
                project.collapsed.insert(row.id)
            } else if let index = rows.firstIndex(where: { $0.id == row.id }),
                      let parent = rows[..<index].last(where: { $0.depth < row.depth }) {
                project.selectedChangeID = parent.id
            }
            return true
        case 124: // → expand
            if let row, row.file == nil, !row.isExpanded { project.collapsed.remove(row.id) }
            return true
        case 36, 76: // ↩
            if let row, row.file == nil { toggle(row) } else { store.focusViewer() }
            return true
        case 53:
            if !project.filter.isEmpty { project.filter = ""; return true }
            return false
        case 51, 117: // ⌫ and ⌦: new files go to the Trash
            store.deleteInContext()
            return true
        case 49: // Space ticks or unticks the selection for the commit, as in the IDE
            store.toggleIncludedSelection(in: project)
            return true
        default:
            return false
        }
    }

    /// "Add to .gitignore" and "Add to .git/info/exclude" for the untracked files and folders the menu applies to.
    private func addIgnoreItems(_ row: ChangeRow, to menu: NSMenu) {
        let targets = store.ignoreTargets(for: row, in: project)
        guard !targets.isEmpty else { return }
        store.addIgnoreItems(targets, in: project, to: menu)
        menu.addItem(.separator())
    }

    /// "Rollback…" and "Delete…" for whatever the menu applies to: the selection if the row is in it, else the row.
    private func addEditItems(_ row: ChangeRow, to menu: NSMenu) {
        let targets = store.editTargets(for: row, in: project)
        let rollback = targets.filter(AppStore.canRollback)
        let delete = targets.filter(AppStore.canDelete)
        if !rollback.isEmpty {
            menu.addItem(ClosureMenuItem(rollback.count == 1 ? L("Rollback…", "回滚…")
                                                             : L("Rollback \(rollback.count) Files…", "回滚 \(rollback.count) 个文件…")) {
                store.rollback(rollback, in: project)
            })
        }
        if !delete.isEmpty {
            menu.addItem(ClosureMenuItem(delete.count == 1 ? L("Delete…", "删除…")
                                                           : L("Delete \(delete.count) Files…", "删除 \(delete.count) 个文件…")) {
                store.delete(delete, in: project)
            })
        }
        if !rollback.isEmpty || !delete.isEmpty { menu.addItem(.separator()) }
    }

    /// Built on the right-click (see `KeyboardList.menu`), rather than a SwiftUI menu kept on every row.
    private func rowMenu(_ row: ChangeRow) -> NSMenu {
        let menu = NSMenu()
        if let file = row.file, file.kind == .conflicted {
            menu.addItem(ClosureMenuItem(L("Resolve…", "解决冲突…")) {
                project.selectedChangeID = row.id
                store.focusViewer()
            })
            menu.addItem(ClosureMenuItem(L("Mark as Resolved", "标记为已解决")) { store.markResolved(file.path, in: project) })
            menu.addItem(.separator())
            menu.addItem(ClosureMenuItem(L("Keep HEAD’s Version", "保留 HEAD 的版本")) { store.takeSide(.ours, path: file.path, in: project) })
            menu.addItem(ClosureMenuItem(L("Take Incoming Version", "采用传入的版本")) { store.takeSide(.theirs, path: file.path, in: project) })
            menu.addItem(.separator())
            store.addOpenInEditorItem(to: menu, root: project.url, path: file.path)
            if !project.isRemote {
                menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) {
                    NSWorkspace.shared.activateFileViewerSelecting([project.url.appendingPathComponent(file.path)])
                })
            }
            menu.addItem(ClosureMenuItem(L("Copy Path", "复制路径")) { store.copyText(file.path) })
            return menu
        }
        if let file = row.file {
            menu.addItem(ClosureMenuItem(L("Show Diff", "查看差异")) {
                project.selectedChangeID = row.id
                store.focusViewer()
            })
            if file.kind != .untracked, file.kind != .added {
                menu.addItem(ClosureMenuItem(L("Show History", "查看历史")) { store.showHistory(path: file.path, in: project) })
            }
            menu.addItem(.separator())
            addEditItems(row, to: menu)
            addIgnoreItems(row, to: menu)
            store.addOpenInEditorItem(to: menu, root: project.url, path: file.path)
            if !project.isRemote {
                menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) {
                    NSWorkspace.shared.activateFileViewerSelecting([project.url.appendingPathComponent(file.path)])
                })
            }
            menu.addItem(ClosureMenuItem(L("Copy Path", "复制路径")) { store.copyText(file.path) })
        } else {
            addEditItems(row, to: menu)
            addIgnoreItems(row, to: menu)
            menu.addItem(ClosureMenuItem(row.isExpanded ? L("Collapse", "折叠") : L("Expand", "展开")) { toggle(row) })
            menu.addItem(ClosureMenuItem(L("Expand All", "全部展开")) { project.collapsed.removeAll() })
        }
        return menu
    }
}

/// Over the Changes list while git is in the middle of a merge or rebase: how many files are still in conflict, and
/// the way out either side (Continue, or Abort back to the start).
/// How far the branch is from its upstream, at the top of the Changes list (#35): commits to push, commits to pull
/// (as of the last fetch), and the buttons for each. Shown only while there is something to do.
private struct SyncBar: View {
    let project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        let ahead = project.status.ahead, behind = project.status.behind
        HStack(spacing: 8) {
            Image(systemName: "arrow.triangle.branch")
                .font(.ui(size: 11, weight: .semibold))
                .foregroundStyle(Color.difText3)
            // "↑2 to push  ↓1 to pull", then the upstream as far as there is room.
            HStack(spacing: 8) {
                if ahead > 0 {
                    Text(L("↑\(ahead) to push", "↑\(ahead) 待推送")).font(.ui(size: 11.5, weight: .semibold)).foregroundStyle(Color.difText)
                        .fixedSize()
                }
                if behind > 0 {
                    Text(L("↓\(behind) to pull", "↓\(behind) 待拉取")).font(.ui(size: 11.5, weight: .semibold)).foregroundStyle(Color.difText)
                        .fixedSize()
                }
                Text(project.status.upstream ?? "")
                    .font(.ui(size: 11))
                    .foregroundStyle(Color.difText3)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            // Ahead of the spacer, so the upstream shows as far as there is room.
            .layoutPriority(1)
            .help(L("Compared with \(project.status.upstream ?? "") as of the last fetch", "与 \(project.status.upstream ?? "") 比较，以上次获取为准"))
            Spacer(minLength: 4)
            if behind > 0 {
                BannerButton(title: L("Pull", "拉取"), prominent: ahead == 0) { store.pull(in: project) }
                    .fixedSize()
                    .disabled(project.activity != nil)
            }
            if ahead > 0 {
                BannerButton(title: L("Push", "推送"), prominent: true) { store.push(in: project) }
                    .fixedSize()
                    .disabled(project.activity != nil)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difChip))
        .padding(.horizontal, 8)
        .padding(.top, 8)
    }

}

private struct OperationBanner: View {
    let project: Project
    let operation: RepoOperation
    @Environment(AppStore.self) private var store

    var body: some View {
        let conflicts = project.status.conflictCount
        HStack(alignment: .center, spacing: 8) {
            Image(systemName: conflicts > 0 ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.ui(size: 12, weight: .semibold))
                .foregroundStyle(conflicts > 0 ? Color.orange : Color.difAdded)
            VStack(alignment: .leading, spacing: 2) {
                Text(operation.title)
                    .font(.ui(size: 11.5, weight: .semibold))
                    .foregroundStyle(Color.difText)
                Text(detail(conflicts))
                    .font(.ui(size: 10.5))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 4)
            if operation != .merge {
                BannerButton(title: L("Continue", "继续"), prominent: true) { store.continueOperation(in: project) }
                    .disabled(conflicts > 0 || project.activity != nil)
                    .opacity(conflicts > 0 ? 0.45 : 1)
                BannerButton(title: L("Skip", "跳过"), prominent: false) { store.skipOperation(in: project) }
                    .disabled(project.activity != nil)
                    .help(L("Leave out the commit it stopped at, and go on", "略过停下的这个提交，继续后面的"))
            }
            BannerButton(title: L("Abort", "中止"), prominent: false) { store.abortOperation(in: project) }
                .disabled(project.activity != nil)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
            .fill((conflicts > 0 ? Color.orange : Color.difAdded).opacity(0.13)))
        .padding(.horizontal, 8)
        .padding(.top, 8)
    }

    private func detail(_ conflicts: Int) -> String {
        if conflicts > 0 {
            return conflicts == 1 ? L("1 file in conflict · open it to pick a side", "1 个文件有冲突 · 打开它选择保留哪一边")
                                  : L("\(conflicts) files in conflict · open each to pick a side", "\(conflicts) 个文件有冲突 · 逐个打开选择保留哪一边")
        }
        return operation == .merge ? L("All resolved · commit to finish the merge", "冲突已全部解决 · 提交即可完成合并")
                                   : L("All resolved · continue", "冲突已全部解决 · 可以继续")
    }
}

struct BannerButton: View {
    var title: String
    var prominent: Bool
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.ui(size: 11, weight: .semibold))
                .foregroundStyle(prominent ? Color.difOnAccent : Color.difText)
                .padding(.horizontal, 9)
                .frame(height: UI.s(22))
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(prominent ? Color.difAccent.opacity(hovering ? 0.85 : 1) : Color.difText.opacity(hovering ? 0.16 : 0.09)))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// A filter the list is under, with ✕ to drop it: the branch the Log lists, or the file whose history it lists.
struct FilterChip: View {
    var symbol: String
    var text: String
    var help: String
    var clearHelp: String
    var onClear: () -> Void

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: symbol).font(.ui(size: 9.5, weight: .semibold))
            Text(text).font(.ui(size: 11.5, weight: .medium)).lineLimit(1).truncationMode(.middle)
            Button(action: onClear) {
                Image(systemName: "xmark").font(.ui(size: 8, weight: .bold)).padding(3).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(clearHelp)
        }
        .foregroundStyle(Color.difAccent)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Capsule().fill(Color.difSelection))
        .help(help)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10)
        .padding(.top, 4)
    }
}

// MARK: - Comparison

/// The Changes tab while it compares the working tree with another commit or branch: every file that differs from
/// it, committed since or not. Nothing here rolls back or commits; ✕ goes back to the local changes.
struct ComparisonList: View {
    @Bindable var project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        let rows = ChangeTree.rows(changes: project.compareChanges, flat: store.settings.flatList, collapsed: project.compareCollapsed,
                                   filter: project.filter, splitUnversioned: true)
        VStack(spacing: 0) {
            if let comparison = project.comparison {
                if let stash = comparison.stash {
                    StashBanner(entry: stash, project: project)
                } else {
                    ComparisonBanner(comparison: comparison, project: project) { store.endComparison() }
                }
            }
            if project.compareChanges.count > 8 || !project.filter.isEmpty {
                FilterField(text: $project.filter, placeholder: L("Filter files", "筛选文件"))
            }
            if project.compareChanges.isEmpty {
                if project.isLoadingCompare {
                    Spacer()
                    ProgressView().controlSize(.small)
                    Spacer()
                } else if let error = project.compareError {
                    EmptyListState(symbol: "exclamationmark.triangle", title: error, detail: "")
                } else {
                    let title = project.comparison?.title ?? ""
                    EmptyListState(symbol: "equal.circle", title: L("No differences", "没有差异"),
                                   detail: project.comparison?.other.map { other in
                                       L("\(title) and \(other.title) have the same files.", "\(title) 与 \(other.title) 的文件完全相同。")
                                   } ?? L("The working tree is the same as \(title).", "工作区与 \(title) 完全相同。"))
                }
            } else if rows.isEmpty {
                EmptyListState(symbol: "line.3.horizontal.decrease.circle", title: L("No files match", "没有匹配的文件"), detail: "")
            } else {
                KeyboardList(rows: rows, selection: $project.compareSelectedID, focusToken: store.listFocusToken,
                             onKey: { event, row in handleKey(event, row, rows) },
                             onDoubleClick: { row in
                                 if row.file != nil { store.focusViewer() } else { toggle(row) }
                             },
                             menu: { row in menu(row) },
                             dragURLs: { row in
                                 // Only a comparison with the working tree has its files on disk.
                                 guard project.comparison?.head == nil else { return [] }
                                 return project.existingURLs(row.file.map { [$0] } ?? [])
                             }) { row, _, _ in
                    ChangeRowView(row: row, showDirectory: store.settings.flatList) { toggle(row) }
                }
            }
        }
        .onChange(of: project.compareSelectedID) { _, _ in store.compareSelectionChanged(project) }
    }

    private func toggle(_ row: ChangeRow) {
        guard row.file == nil else { return }
        if project.compareCollapsed.contains(row.id) { project.compareCollapsed.remove(row.id) } else { project.compareCollapsed.insert(row.id) }
    }

    private func handleKey(_ event: NSEvent, _ row: ChangeRow?, _ rows: [ChangeRow]) -> Bool {
        switch event.keyCode {
        case 123: // ← collapse, or move to the parent row
            guard let row else { return true }
            if row.file == nil, row.isExpanded {
                project.compareCollapsed.insert(row.id)
            } else if let index = rows.firstIndex(where: { $0.id == row.id }),
                      let parent = rows[..<index].last(where: { $0.depth < row.depth }) {
                project.compareSelectedID = parent.id
            }
            return true
        case 124: // → expand
            if let row, row.file == nil, !row.isExpanded { project.compareCollapsed.remove(row.id) }
            return true
        case 36, 76: // ↩
            if let row, row.file == nil { toggle(row) } else { store.focusViewer() }
            return true
        case 53:
            if !project.filter.isEmpty { project.filter = ""; return true }
            return false
        default:
            return false
        }
    }

    private func menu(_ row: ChangeRow) -> NSMenu? {
        let menu = NSMenu()
        guard let file = row.file else {
            menu.addItem(ClosureMenuItem(row.isExpanded ? L("Collapse", "折叠") : L("Expand", "展开")) { toggle(row) })
            menu.addItem(ClosureMenuItem(L("Expand All", "全部展开")) { project.compareCollapsed.removeAll() })
            return menu
        }
        menu.addItem(ClosureMenuItem(L("Show Diff", "查看差异")) {
            project.compareSelectedID = row.id
            store.focusViewer()
        })
        if file.kind != .untracked {
            menu.addItem(ClosureMenuItem(L("Show History", "查看历史")) { store.showHistory(path: file.path, in: project) })
        }
        menu.addItem(.separator())
        store.addOpenInEditorItem(to: menu, root: project.url, path: file.path)
        if !project.isRemote {
            menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) {
                NSWorkspace.shared.activateFileViewerSelecting([project.url.appendingPathComponent(file.path)])
            })
        }
        menu.addItem(ClosureMenuItem(L("Copy Path", "复制路径")) { store.copyText(file.path) })
        return menu
    }
}

/// What the Changes tab compares with, over its list.
private struct ComparisonBanner: View {
    var comparison: Comparison
    var project: Project
    var onClose: () -> Void
    @Environment(AppStore.self) private var store

    var body: some View {
        HStack(alignment: .top, spacing: 7) {
            Image(systemName: "arrow.left.arrow.right")
                .font(.ui(size: 10.5, weight: .semibold))
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(headline)
                    .font(.ui(size: 11.5, weight: .semibold))
                    .foregroundStyle(Color.difAccent)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(comparison.other.map { other in
                    L("\(String(comparison.base.prefix(7))) → \(String(other.hash.prefix(7))), what the later commits changed",
                      "\(String(comparison.base.prefix(7))) → \(String(other.hash.prefix(7)))，其间提交的全部改动")
                } ?? L("\(String(comparison.base.prefix(7))) → working tree, commits included",
                       "\(String(comparison.base.prefix(7))) → 工作区，含其间的提交"))
                    .font(.ui(size: 10.5))
                    .foregroundStyle(Color.difText3)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                // The commits each side has and the other does not (#37), shown in the Log on a click.
                if let sides = project.comparisonSides, let counts = project.compareCounts {
                    ComparisonCountPills(sides: sides, counts: counts, picked: nil) { store.showComparisonCommits(newerSide: $0, in: project) }
                        .padding(.top, 3)
                }
            }
            Spacer(minLength: 4)
            Button(action: onClose) {
                Image(systemName: "xmark").font(.ui(size: 9, weight: .bold)).foregroundStyle(Color.difText2)
                    .padding(4).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(L("Stop comparing · back to the local changes", "退出比较 · 回到本地变更"))
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difSelection))
        .padding(.horizontal, 8)
        .padding(.top, 8)
        .help(comparison.other.map { "\(comparison.base)\n\($0.hash)" } ?? comparison.base)
    }

    private var headline: String {
        if let other = comparison.other {
            return L("Comparing \(comparison.title) with \(other.title)", "比较 \(comparison.title) 与 \(other.title)")
        }
        return comparison.forkPoint ? L("Since forking from \(comparison.title)", "自从与 \(comparison.title) 分叉以来")
                                    : L("Compared with \(comparison.title)", "与 \(comparison.title) 比较")
    }
}

/// "↑5 only on feature  ↓3 only on main": how many commits each side of a comparison has that the other does not
/// (#37). A click lists that side's in the Log; `picked` is the side the Log lists, if it does.
struct ComparisonCountPills: View {
    var sides: (newer: String, older: String)
    var counts: CompareCounts
    var picked: Bool?
    var onPick: (Bool) -> Void

    var body: some View {
        // When both do not fit, the shorter keeps its width and the longer is cut in the middle.
        let newerText = Self.text(newer: true, count: counts.newer, title: sides.newer)
        let olderText = Self.text(newer: false, count: counts.older, title: sides.older)
        HStack(spacing: 6) {
            pill(newer: true, text: newerText, count: counts.newer, title: sides.newer, other: sides.older)
                .layoutPriority(newerText.count <= olderText.count ? 1 : 0)
            pill(newer: false, text: olderText, count: counts.older, title: sides.older, other: sides.newer)
                .layoutPriority(olderText.count < newerText.count ? 1 : 0)
        }
    }

    private static func text(newer: Bool, count: Int, title: String) -> String {
        newer ? L("↑\(count) only on \(title)", "↑\(count) 只在 \(title) 上") : L("↓\(count) only on \(title)", "↓\(count) 只在 \(title) 上")
    }

    private func pill(newer: Bool, text: String, count: Int, title: String, other: String) -> some View {
        let isPicked = picked == newer
        return Button { onPick(newer) } label: {
            Text(text)
                .font(.ui(size: 11, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .foregroundStyle(isPicked ? Color.difOnAccent : (count == 0 ? Color.difText3 : Color.difAccent))
                .padding(.horizontal, 7)
                .frame(height: UI.s(20))
                .background(Capsule().fill(isPicked ? Color.difAccent : Color.difWindow.opacity(0.7)))
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help(L("\(count) commits on \(title) that \(other) does not have · show them in the Log",
                "\(title) 上有、\(other) 上没有的 \(count) 个提交 · 在提交历史里查看"))
    }
}

/// Over the Log while it lists one side of a comparison (#37): which comparison, the two sides to switch between,
/// and ✕ back to HEAD's history.
private struct ComparisonCommitsBar: View {
    var range: LogRange
    var project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.left.arrow.right").font(.ui(size: 9.5, weight: .semibold))
                Text(L("Commits only on \(range.includeTitle), not on \(range.excludeTitle)",
                       "只在 \(range.includeTitle) 上、不在 \(range.excludeTitle) 上的提交"))
                    .font(.ui(size: 11.5, weight: .medium))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 4)
                Button { store.endComparisonCommits(in: project) } label: {
                    Image(systemName: "xmark").font(.ui(size: 8, weight: .bold)).padding(3).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L("Back to the whole Log", "回到完整历史"))
            }
            .foregroundStyle(Color.difAccent)
            if let sides = project.comparisonSides, let counts = project.compareCounts {
                ComparisonCountPills(sides: sides, counts: counts, picked: range.newerSide) { newer in
                    if newer != range.newerSide { store.showComparisonCommits(newerSide: newer, in: project) }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difSelection))
        .padding(.horizontal, 8)
        .padding(.top, 6)
    }
}

/// Over the list while it shows what a stash holds: the stash, and what to do with it.
private struct StashBanner: View {
    var entry: StashEntry
    var project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(alignment: .top, spacing: 7) {
                Image(systemName: "tray.full")
                    .font(.ui(size: 10.5, weight: .semibold))
                    .foregroundStyle(Color.difAccent)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(entry.title)
                        .font(.ui(size: 11.5, weight: .semibold))
                        .foregroundStyle(Color.difAccent)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text([entry.name, entry.branch.map { L("on \($0)", "在 \($0) 上") }, entry.date.formatted(.relative(presentation: .named))]
                            .compactMap { $0 }.joined(separator: " · "))
                        .font(.ui(size: 10.5))
                        .foregroundStyle(Color.difText3)
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                Button { store.endComparison(in: project) } label: {
                    Image(systemName: "xmark").font(.ui(size: 9, weight: .bold)).foregroundStyle(Color.difText2)
                        .padding(4).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L("Close · back to the local changes", "关闭 · 回到本地变更"))
            }
            HStack(spacing: 6) {
                BannerButton(title: L("Apply", "应用"), prominent: true) { store.applyStash(entry, drop: false, in: project) }
                    .help(L("Bring its changes back; it stays in the list", "恢复它的改动；它仍留在列表里"))
                BannerButton(title: L("Pop", "弹出"), prominent: false) { store.applyStash(entry, drop: true, in: project) }
                    .help(L("Bring its changes back, then drop it", "恢复它的改动，然后从列表删除"))
                Spacer(minLength: 4)
                BannerButton(title: L("Drop…", "删除…"), prominent: false) { store.dropStash(entry, in: project) }
                    .help(L("Delete it from the list without applying it", "不应用，直接从列表删除"))
            }
            .disabled(project.activity != nil)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difSelection))
        .padding(.horizontal, 8)
        .padding(.top, 8)
        .help("\(entry.name) \(entry.hash)")
    }
}

struct FilterField: View {
    @Binding var text: String
    var placeholder: String
    /// Smaller when buttons follow the field on the same line.
    var trailingPadding: CGFloat = 8

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "line.3.horizontal.decrease")
                .font(.ui(size: 11, weight: .medium))
                .foregroundStyle(Color.difText3)
            TextField(placeholder, text: $text)
                .textFieldStyle(.plain)
                .font(.ui(size: 12))
            if !text.isEmpty {
                Button { text = "" } label: {
                    Image(systemName: "xmark.circle.fill").font(.ui(size: 11)).foregroundStyle(Color.difText3)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 9)
        .frame(height: UI.s(26))
        .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.difChip))
        .padding(.leading, 8)
        .padding(.trailing, trailingPadding)
        .padding(.top, 8)
        .padding(.bottom, 2)
    }
}

struct ChangeRowView: View {
    var row: ChangeRow
    var showDirectory: Bool
    /// The commit tick; nil where there is nothing to commit (a commit's own file list).
    var inclusion: Inclusion? = nil
    /// The staging-area mode (#35): the tick stages and unstages.
    var staging = false
    var onToggleInclusion: () -> Void = {}
    var onToggle: () -> Void

    var body: some View {
        HStack(spacing: 5) {
            Spacer().frame(width: CGFloat(row.depth) * 12 + 6)
            switch row.kind {
            case .repository(let title, let branch, let count):
                chevron
                tick
                Image(systemName: "shippingbox").font(.ui(size: 11)).foregroundStyle(Color.difText2)
                Text(title).font(.ui(size: 12, weight: .semibold)).foregroundStyle(Color.difText).lineLimit(1).truncationMode(.head)
                    .layoutPriority(1)
                if let branch {
                    Text(branch).font(.ui(size: 11)).foregroundStyle(Color.difText3).lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 4)
                Text(count == 1 ? L("1 file", "1 个文件") : L("\(count) files", "\(count) 个文件"))
                    .font(.ui(size: 11)).foregroundStyle(Color.difText3).fixedSize()
            case .group(let title, let count):
                chevron
                tick
                Text(title).font(.ui(size: 12, weight: .semibold)).foregroundStyle(Color.difText)
                Text(count == 1 ? L("1 file", "1 个文件") : L("\(count) files", "\(count) 个文件"))
                    .font(.ui(size: 11)).foregroundStyle(Color.difText3)
                Spacer(minLength: 0)
            case .directory(let name, let count):
                chevron
                tick
                Image(systemName: "folder.fill").font(.ui(size: 11)).foregroundStyle(Color(NSColor(hex: 0x7C9CCB)))
                Text(name).font(.ui(size: 12.5)).foregroundStyle(Color.difText2).lineLimit(1).truncationMode(.head)
                Text("\(count)").font(.ui(size: 10.5)).foregroundStyle(Color.difText3)
                Spacer(minLength: 0)
            case .file(let change):
                Spacer().frame(width: UI.s(12))
                tick
                FileIcon(path: change.path)
                Text(change.name)
                    .font(.ui(size: 12.5))
                    .foregroundStyle(Color.status(change.kind))
                    .strikethrough(change.kind == .deleted, color: Color.status(.deleted).opacity(0.7))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .layoutPriority(1)
                if showDirectory, !change.directory.isEmpty {
                    Text(change.directory).font(.ui(size: 11)).foregroundStyle(Color.difText3).lineLimit(1).truncationMode(.head)
                }
                Spacer(minLength: 4)
                StatBadge(additions: change.additions, deletions: change.deletions, size: 10.5)
                Text(change.kind.letter)
                    .font(.ui(size: 10.5, weight: .bold, design: .rounded))
                    .foregroundStyle(Color.status(change.kind))
                    .frame(width: UI.s(14))
            }
        }
        .padding(.trailing, 14)
        .help(helpText)
    }

    private var helpText: String {
        guard let change = row.file else { return "" }
        if let old = change.oldPath { return "\(old) → \(change.path)" }
        return change.path
    }

    @ViewBuilder
    private var tick: some View {
        if let inclusion {
            CommitCheckbox(state: inclusion, staging: staging, action: onToggleInclusion)
        }
    }

    private var chevron: some View {
        Image(systemName: "chevron.right")
            .font(.ui(size: 8.5, weight: .bold))
            .foregroundStyle(Color.difText3)
            .rotationEffect(.degrees(row.isExpanded ? 90 : 0))
            .frame(width: UI.s(12), height: UI.s(16))
            .contentShape(Rectangle())
            .onTapGesture(perform: onToggle)
    }
}

struct EmptyListState: View {
    var symbol: String
    var title: String
    var detail: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.ui(size: 28, weight: .light)).foregroundStyle(Color.difText3)
            Text(title).font(.ui(size: 13, weight: .medium)).foregroundStyle(Color.difText2)
            if !detail.isEmpty {
                Text(detail).font(.ui(size: 11.5)).foregroundStyle(Color.difText3).multilineTextAlignment(.center).lineLimit(4)
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

// MARK: - Log

struct LogPanel: View {
    @Bindable var project: Project
    @Environment(AppStore.self) private var store
    @State private var filesFocusToken = 0
    @State private var searchWork: DispatchWorkItem?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                FilterField(text: Binding(get: { project.logQuery }, set: { value in
                    project.logQuery = value
                    scheduleSearch()
                }), placeholder: L("Search message, author or hash", "搜索提交信息、作者或哈希"))
                IconButton(symbol: "arrow.triangle.branch", help: L("Show all branches", "显示所有分支"),
                           isActive: project.logAllBranches, size: 11.5) {
                    project.logAllBranches.toggle()
                    if project.logAllBranches { project.logRef = nil; project.logRange = nil }
                    project.loadLog(reset: true)
                }
                .padding(.top, 6)
                .padding(.trailing, 6)
            }
            if let history = project.history {
                // The Log lists one file's commits (or its lines'); ✕ goes back to the branch.
                FilterChip(symbol: history.lines == nil ? "clock.arrow.circlepath" : "text.line.first.and.arrowtriangle.forward",
                           text: L("History of \(history.label)", "\(history.label) 的历史"),
                           help: history.rev == "HEAD" ? history.path : "\(history.path) @ \(history.rev.prefix(7))",
                           clearHelp: L("Back to the whole Log", "回到完整历史")) { store.endHistory() }
            }
            if let range = project.logRange {
                ComparisonCommitsBar(range: range, project: project)
            }
            if let label = project.logRefLabel {
                // The Log lists a branch picked in the Git graph; ✕ goes back to the current branch.
                FilterChip(symbol: "arrow.triangle.branch", text: label, help: label,
                           clearHelp: L("Back to the current branch", "回到当前分支")) {
                    project.logRef = nil
                    project.loadLog(reset: true)
                }
            }
            if project.commits.isEmpty {
                if project.isLoadingLog {
                    Spacer()
                    ProgressView().controlSize(.small)
                    Spacer()
                } else if let history = project.history {
                    EmptyListState(symbol: "clock", title: history.lines == nil ? L("No commits changed this file", "没有提交改动过这个文件")
                                                                                 : L("No commits changed these lines", "没有提交改动过这些行"),
                                   detail: project.logQuery.isEmpty ? "" : L("Nothing matches the search.", "没有符合搜索条件的提交。"))
                } else if let range = project.logRange {
                    EmptyListState(symbol: "checkmark.circle", title: L("No commits only on \(range.includeTitle)", "没有只在 \(range.includeTitle) 上的提交"),
                                   detail: project.logQuery.isEmpty ? L("Every commit on \(range.includeTitle) is on \(range.excludeTitle) too.",
                                                                        "\(range.includeTitle) 上的提交，\(range.excludeTitle) 上都有。")
                                                                    : L("Nothing matches the search.", "没有符合搜索条件的提交。"))
                } else {
                    EmptyListState(symbol: "clock", title: L("No commits", "没有提交"), detail: "")
                }
            } else {
                GeometryReader { proxy in
                    let room = proxy.size.height
                    let height = Self.detailHeight(chosen: store.settings.logDetailsHeight, room: room)
                    VStack(spacing: 0) {
                        commits
                        // Dragged up, the details take all but two and a half commits, and show that many more of
                        // the commit's files. The height is kept; a double-click puts back the usual one.
                        HorizontalResizeHandle(height: Binding(get: { height }, set: { store.settings.logDetailsHeight = $0 }),
                                               range: Self.leastDetailHeight...Self.mostDetailHeight(room: room),
                                               onEnd: { store.settings.save() },
                                               onDoubleClick: {
                                                   store.settings.logDetailsHeight = nil
                                                   store.settings.save()
                                               })
                        CommitDetail(project: project, focusToken: filesFocusToken, height: height)
                            .frame(height: height)
                    }
                }
            }
        }
        .onChange(of: project.selectedCommitID) { _, _ in store.commitSelectionChanged(project) }
        .onChange(of: project.selectedCommitFileID) { _, _ in store.commitFileSelectionChanged(project) }
        .onAppear {
            // A load already running (one asked for by the Git graph) is not replaced by a plain one.
            if project.commits.isEmpty {
                if !project.isLoadingLog { project.loadLog(reset: true) }
            } else if project.commitFiles.isEmpty {
                store.commitSelectionChanged(project)
            }
        }
    }

    static let leastDetailHeight: Double = 120
    static let usualDetailHeight: Double = 260

    /// The most the details may take of the `room` they share with the commits: what leaves two and a half commits.
    static func mostDetailHeight(room: CGFloat) -> Double {
        max(leastDetailHeight, Double(room - 1 - UI.s(44) * 2.5).rounded(.down))
    }

    /// How tall the details are: as dragged, or the usual height, within what `room` allows. In a window too short
    /// for even the least, a row of commits stays.
    static func detailHeight(chosen: Double?, room: CGFloat) -> Double {
        let height = min(max(chosen ?? usualDetailHeight, leastDetailHeight), mostDetailHeight(room: room))
        return max(0, min(height, Double(room - 1 - UI.s(44))))
    }

    /// The least a message may be dragged to: two lines.
    static var leastMessageRoom: CGFloat { UI.s(36) }

    /// The most a long message may take of the details `panel`: as dragged (`chosen`), or else what the commit's
    /// files leave, but half at least.
    static func messageRoom(panel: CGFloat, fileRows: Int, chosen: Double? = nil) -> CGFloat {
        if let chosen { return min(max(CGFloat(chosen), leastMessageRoom), mostMessageRoom(panel: panel, fileRows: fileRows)) }
        // The padding above and below, the author's line and the hairline under them; then all the files' rows.
        let files = UI.s(24) * CGFloat(max(fileRows, 1)) + 8
        return max(UI.s(68), panel * 0.5, panel - UI.s(37) - files)
    }

    /// The most the line under a message may be dragged down to in the details `panel`: what leaves two of the
    /// commit's files (one when it has one), but two lines of the message at least.
    static func mostMessageRoom(panel: CGFloat, fileRows: Int) -> CGFloat {
        max(leastMessageRoom, panel - UI.s(37) - UI.s(24) * CGFloat(min(max(fileRows, 1), 2)) - 8)
    }

    /// The commits, newest first; more load on the way down.
    private var commits: some View {
        KeyboardList(rows: project.commits,
                     selection: Binding(get: { project.selectedCommitID }, set: { id in
                         project.selectedCommitID = id
                         store.pickedInLog(project, commitChanged: true)
                     }),
                     multiSelection: $project.selectedCommitIDs,
                     focusToken: store.listFocusToken, rowHeight: 44,
                     onKey: { event, _ in
                         if event.keyCode == 124 || event.keyCode == 36 { filesFocusToken += 1; return true }
                         return false
                     },
                     onDoubleClick: { _ in filesFocusToken += 1 },
                     onLastRowAppear: { if project.hasMoreCommits { project.loadLog(reset: false) } },
                     menu: { commit in store.logCommitMenu(commit, in: project) }) { commit, _, _ in
            CommitRowView(commit: commit)
        }
    }

    private func scheduleSearch() {
        searchWork?.cancel()
        let work = DispatchWorkItem { project.loadLog(reset: true) }
        searchWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: work)
    }
}

private struct CommitRowView: View {
    var commit: Commit

    private static let relative: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        return formatter
    }()

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            LabelsAndSubject(spacing: 5) {
                if !commit.refs.isEmpty { RefLabels(refs: commit.refs, spacing: 5) }
                Text(commit.subject)
                    .font(.ui(size: 12.5))
                    .foregroundStyle(Color.difText)
                    .lineLimit(1)
            }
            HStack(spacing: 6) {
                Text(commit.author).lineLimit(1)
                Text("·")
                Text(Self.relative.localizedString(for: commit.date, relativeTo: Date()))
                Spacer(minLength: 4)
                if commit.isMerge {
                    Image(systemName: "arrow.triangle.merge").font(.ui(size: 9))
                }
                Text(commit.shortHash).font(.code(10.5))
            }
            .font(.ui(size: 11))
            .foregroundStyle(Color.difText3)
        }
        .padding(.horizontal, 14)
    }
}

/// A branch or tag on a commit, as `git log --decorate=full --format=%D` names them:
/// "HEAD -> refs/heads/main", "refs/remotes/origin/main", "tag: refs/tags/v1", "HEAD".
struct RefChip: View {
    var label: RefLabel

    var body: some View {
        let tint = Self.tint(label.kind)
        HStack(spacing: 4) {
            Text(label.name)
                .foregroundStyle(tint)
                .layoutPriority(1)
            // A local branch with its copies on remotes at the same commit: "main │ origin".
            ForEach(label.remotes, id: \.self) { remote in
                Rectangle().fill(tint.opacity(0.35)).frame(width: 1, height: UI.s(10))
                Text(remote).foregroundStyle(Self.tint(.remote))
            }
        }
        .font(.ui(size: 10, weight: .semibold))
        .lineLimit(1)
        .padding(.horizontal, 5)
        .padding(.vertical, 1)
        .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(tint.opacity(0.16)))
        .anchorPreference(key: RefChipFrames.self, value: .bounds) { [.init(labels: [label], bounds: $0)] }
    }

    /// Remote branches in a quieter colour than local ones; the checked-out one in green.
    static func tint(_ kind: RefLabel.Kind) -> Color {
        switch kind {
        case .tag: return Color(NSColor(hex: 0xD9A520))
        case .head: return Color.difAdded
        case .remote: return Color(NSColor(hex: 0x9A7FE0))
        case .local, .other: return Color.difAccent
        }
    }
}

/// Where a row's labels are, for the Git Graph to give each its own right-click menu and double-click (#36). The "+N"
/// after them stands for the labels it counts.
struct RefChipFrames: PreferenceKey {
    struct Item {
        var labels: [RefLabel]
        var bounds: Anchor<CGRect>
    }

    static let defaultValue: [Item] = []
    static func reduce(value: inout [Item], nextValue: () -> [Item]) { value += nextValue() }
}

/// Up to three of a commit's branch and tag labels, as many as fit whole, and "+N" for the others. When not even the
/// first fits whole, it is shortened.
struct RefLabels: View {
    var labels: [RefLabel]
    var spacing: CGFloat

    init(refs: [String], spacing: CGFloat) {
        self.labels = RefLabel.labels(refs)
        self.spacing = spacing
    }

    var body: some View {
        // The first that fits whole; when none does, the last, made to fit.
        ViewThatFits(in: .horizontal) {
            if labels.count >= 3 { chips(3) }
            if labels.count >= 2 { chips(2) }
            chips(1)
        }
    }

    private func chips(_ count: Int) -> some View {
        HStack(spacing: spacing) {
            ForEach(labels.prefix(count), id: \.self) { label in RefChip(label: label) }
            if labels.count > count {
                Text("+\(labels.count - count)")
                    .font(.ui(size: 10, weight: .semibold))
                    .foregroundStyle(Color.difText3)
                    .fixedSize()
                    .anchorPreference(key: RefChipFrames.self, value: .bounds) { [.init(labels: Array(labels.dropFirst(count)), bounds: $0)] }
            }
        }
    }
}

/// A commit's labels, then its subject. The labels never crowd the subject out: it keeps half the width, or all it
/// needs when that is less, and the labels make do with the rest.
struct LabelsAndSubject: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let ideal = sizes.map(\.width).reduce(0, +) + spacing * CGFloat(max(sizes.count - 1, 0))
        return CGSize(width: proposal.width ?? ideal, height: sizes.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let subject = subviews.last else { return }
        var x = bounds.minX
        if subviews.count > 1 {
            let kept = min(subject.sizeThatFits(.unspecified).width, bounds.width / 2)
            let room = ProposedViewSize(width: max(bounds.width - kept - spacing, 0), height: bounds.height)
            subviews[0].place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: room)
            x += subviews[0].sizeThatFits(room).width + spacing
        }
        subject.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading,
                      proposal: ProposedViewSize(width: max(bounds.maxX - x, 0), height: bounds.height))
    }
}

/// The selected commit's message and changed files.
private struct CommitDetail: View {
    @Bindable var project: Project
    var focusToken: Int
    /// The whole panel's height, which a long message and the files share.
    var height: CGFloat
    @Environment(AppStore.self) private var store
    /// How tall the message shows and how tall all of it is: where a drag of the line under it starts, and how far
    /// down the line can go.
    @State private var shownMessage: CGFloat = 0
    @State private var wholeMessage: CGFloat = 0
    @State private var dragStart: CGFloat?

    var body: some View {
        let rows = ChangeTree.rows(changes: project.commitFiles, flat: store.settings.flatList,
                                   collapsed: project.commitCollapsed, filter: "", splitUnversioned: false)
        VStack(spacing: 0) {
            if let commit = project.selectedCommit {
                VStack(alignment: .leading, spacing: 4) {
                    message(project.commitBody.isEmpty ? commit.subject : project.commitBody, fileRows: rows.count)
                        .id(commit.hash) // another commit's message starts at its top
                    HStack(spacing: 6) {
                        Text(commit.author)
                        Text(commit.date.formatted(date: .abbreviated, time: .shortened))
                        Spacer()
                        Button {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(commit.hash, forType: .string)
                            store.showToast(L("Copied \(commit.shortHash)", "已复制 \(commit.shortHash)"))
                        } label: {
                            HStack(spacing: 3) {
                                Text(commit.shortHash).font(.code(10.5))
                                Image(systemName: "doc.on.doc").font(.ui(size: 9))
                            }
                        }
                        .buttonStyle(.plain)
                        .help(L("Copy full hash", "复制完整哈希"))
                    }
                    .font(.ui(size: 11))
                    .foregroundStyle(Color.difText3)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                // Laid out before the files, which take what it leaves: else the two would share the panel evenly.
                .layoutPriority(1)
                messageLine(fileRows: rows.count)
            }
            KeyboardList(rows: rows,
                         selection: Binding(get: { project.selectedCommitFileID }, set: { id in
                             project.selectedCommitFileID = id
                             store.pickedInLog(project, commitChanged: false)
                         }),
                         focusToken: focusToken + store.logFilesFocusToken,
                         onKey: { event, row in
                             switch event.keyCode {
                             case 123:
                                 if let row, row.file == nil, row.isExpanded { project.commitCollapsed.insert(row.id) } else { store.focusList() }
                                 return true
                             case 124:
                                 if let row, row.file == nil { project.commitCollapsed.remove(row.id) }
                                 return true
                             case 36, 76:
                                 if let row, row.file == nil { toggle(row) } else { store.focusViewer() }
                                 return true
                             case 53:
                                 store.focusList()
                                 return true
                             default:
                                 return false
                             }
                         },
                         onDoubleClick: { row in
                             if row.file != nil { store.focusViewer() } else { toggle(row) }
                         },
                         menu: { row in
                             guard let file = row.file, let commit = project.selectedCommit else { return nil }
                             return store.commitFileMenu(file, in: commit, project: project)
                         }) { row, _, _ in
                ChangeRowView(row: row, showDirectory: store.settings.flatList) { toggle(row) }
            }
        }
    }

    /// The whole message, subject and body. A short one takes the room it needs. A long one gets what the files
    /// below leave, but half the panel at least, and scrolls there, fading at the foot so that it shows there is
    /// more. So many files get the other half, and the taller the panel is dragged, the more of them show. The line
    /// under the message moves that share: dragged, it sets the most every message takes.
    private func message(_ text: String, fileRows: Int) -> some View {
        let fade = UI.s(14)
        let label = Text(text)
            .font(.ui(size: 12))
            .foregroundStyle(Color.difText)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            // All of it, scrolling or not: how far down the line under it can be dragged.
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { wholeMessage = $0 }
        let room = LogPanel.messageRoom(panel: height, fileRows: fileRows, chosen: store.settings.logMessageHeight)
        return ViewThatFits(in: .vertical) {
            label
            ScrollView {
                // Scrolled to the end, the last line comes clear of the fade.
                label.padding(.bottom, fade)
            }
            .mask {
                VStack(spacing: 0) {
                    Color.black
                    LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: fade)
                }
            }
        }
        // As tall as the message, up to the room: the scrolling one is picked only when the message is taller.
        .frame(maxHeight: room)
        .fixedSize(horizontal: false, vertical: true)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { shownMessage = $0 }
    }

    /// The line between the message and the files. Dragged, it sets the most a message takes, for every commit: a
    /// shorter one still takes only what it needs. A double-click shares the details out by themselves again.
    private func messageLine(fileRows: Int) -> some View {
        DividerGrip(axis: .rows, color: .difHairline, onDrag: { translation in
            guard let translation else {
                if dragStart != nil { store.settings.save() }
                dragStart = nil
                return
            }
            let start = dragStart ?? shownMessage
            if dragStart == nil { dragStart = start }
            // A message too short to scroll in two lines cannot be made shorter.
            let least = min(LogPanel.leastMessageRoom, start)
            let most = max(least, min(wholeMessage, LogPanel.mostMessageRoom(panel: height, fileRows: fileRows)))
            let value = min(most, max(least, start + translation)).rounded()
            // Only a drag that moves the line: one past the end of a short message leaves the setting as it was.
            if abs(value - shownMessage) >= 1 { store.settings.logMessageHeight = Double(value) }
        }, onDoubleClick: {
            store.settings.logMessageHeight = nil
            store.settings.save()
        })
    }

    private func toggle(_ row: ChangeRow) {
        guard row.file == nil else { return }
        if project.commitCollapsed.contains(row.id) { project.commitCollapsed.remove(row.id) } else { project.commitCollapsed.insert(row.id) }
    }
}
