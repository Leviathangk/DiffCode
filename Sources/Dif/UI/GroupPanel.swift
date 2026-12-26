import AppKit
import SwiftUI

/// Middle column for a group (#32): the changes of all its repositories, each under its own header, and one message
/// that commits each repository's ticked files.
struct GroupPanel: View {
    let folder: String
    @Environment(AppStore.self) private var store
    @State private var kept = Kept<ListingKey, ChangeListing>()

    var body: some View {
        @Bindable var store = store
        let members = store.groupProjects(folder)
        let listing = kept.value(for: store.groupListingKey(folder, members)) { store.groupListing(store.groupMembers(folder, projects: members)) }
        let rows = listing.rows
        // Read here, so that a tick changing draws the rows again.
        let _ = members.forEach { _ = ($0.commitOverrides, $0.excludedLines) }
        let total = members.reduce(0) { $0 + $1.listedFiles.count }
        // Narrowed to a folder, one may have changes elsewhere.
        let leftOut = members.reduce(0) { $0 + $1.leftOut }
        VStack(spacing: 0) {
            tabs(total: total)
            Rectangle().fill(Color.difHairline).frame(height: 1)
            GeometryReader { proxy in
                VStack(spacing: 0) {
                    if total > 8 || !store.groupFilter.isEmpty {
                        FilterField(text: $store.groupFilter, placeholder: L("Filter files", "筛选文件"))
                    }
                    if total == 0 {
                        if members.allSatisfy(\.hasLoaded), leftOut > 0 {
                            EmptyListState(symbol: "checkmark.seal", title: L("No changes to show", "没有可显示的改动"),
                                           detail: leftOut == 1 ? L("1 change is outside the folder its repository is narrowed to.", "有 1 个改动在仓库“只看”的文件夹之外。")
                                                                : L("\(leftOut) changes are outside the folders their repositories are narrowed to.",
                                                                    "有 \(leftOut) 个改动在仓库“只看”的文件夹之外。"))
                        } else if members.allSatisfy(\.hasLoaded) {
                            EmptyListState(symbol: "checkmark.seal", title: L("Every repository is clean", "所有仓库都很干净"),
                                           detail: members.count == 1 ? L("1 repository in this group", "这个分组里有 1 个仓库")
                                                                      : L("\(members.count) repositories in this group", "这个分组里有 \(members.count) 个仓库"))
                        } else {
                            Spacer()
                        }
                    } else if rows.isEmpty {
                        EmptyListState(symbol: "line.3.horizontal.decrease.circle", title: L("No files match", "没有匹配的文件"), detail: "")
                    } else {
                        list(listing, members)
                    }
                    if total > 0 {
                        GroupCommitPanel(folder: folder, members: members, columnHeight: proxy.size.height)
                    }
                }
            }
        }
        .background(Color.difPanel)
        .onChange(of: store.currentProject?.selectedChangeID) { _, _ in store.followActiveSelection() }
    }

    private func list(_ listing: ChangeListing, _ members: [Project]) -> some View {
        @Bindable var store = store
        let rows = listing.rows
        return KeyboardList(rows: rows,
                            selection: Binding(get: { store.groupSelection }, set: { store.pickInGroup($0) }),
                            multiSelection: $store.groupSelectedIDs,
                            focusToken: store.listFocusToken,
                            holdsPlace: folder,
                            onKey: { event, row in handleKey(event, row, rows) },
                            onDoubleClick: { row in
                                if row.file != nil { store.focusViewer() } else { store.toggleGroupRow(row) }
                            },
                            menu: { row in rowMenu(row) },
                            dragURLs: { row in
                                store.groupEditTargets(for: row, in: folder).flatMap { $0.project.existingURLs($0.files) }
                            }) { row, _, _ in
            ChangeRowView(row: row, directoriesFrom: store.settings.flatList ? project(of: row)?.listedFrom ?? "" : nil,
                          inclusion: store.groupInclusion(row, members: members, listing),
                          staging: store.settings.useStagingArea, onToggleInclusion: { store.toggleGroupInclusion(store.groupFiles(for: [row.id], in: folder)) }) {
                store.toggleGroupRow(row)
            }
        }
    }

    /// The top row, level with the window's title bar, as a repository's own list has it: the list's name and
    /// count, then its buttons.
    private func tabs(total: Int) -> some View {
        HStack(spacing: 4) {
            TabButton(title: L("Changes", "变更"), count: total, shortcut: store.shortcutLabel("view.changes"), isSelected: true) { store.focusList() }
            Text(store.groupName(folder))
                .font(.ui(size: 11.5))
                .foregroundStyle(Color.difText3)
                .lineLimit(1)
                .truncationMode(.middle)
                .help(folder)
            Spacer(minLength: 0)
            let targets = store.groupSelectedFiles().map { ($0.project, $0.files.filter(AppStore.canRollback)) }.filter { !$0.1.isEmpty }
            IconButton(symbol: "arrow.uturn.backward", help: store.tip(L("Rollback…", "回滚…"), "git.rollback"), size: 11.5) {
                store.rollbackInGroup(store.groupSelectedFiles())
            }
            .disabled(targets.isEmpty)
            .opacity(targets.isEmpty ? 0.35 : 1)
            IconButton(symbol: "arrow.clockwise", help: store.tip(L("Refresh", "刷新"), "git.refresh"), size: 11.5) { store.refreshGroup(folder) }
            IconButton(symbol: store.settings.flatList ? "list.bullet" : "list.bullet.indent",
                       help: L("Toggle Tree / Flat List", "切换 目录树 / 平铺列表"), size: 12) {
                store.settings.flatList.toggle()
                store.settings.save()
            }
            if store.hostsSwitches(.list) {
                LayoutSwitches()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, store.isUnderTrafficLights(.list) ? store.trafficLightsRoom : 8)
        .padding(.trailing, 8)
        .frame(height: store.titlebarHeight)
        .clipped()
        .background { if store.isAtTop(.list) { WindowDragArea() } }
    }

    private func handleKey(_ event: NSEvent, _ row: ChangeRow?, _ rows: [ChangeRow]) -> Bool {
        switch event.keyCode {
        case 123: // ← folds, or moves to the row above
            guard let row else { return true }
            if row.file == nil, row.isExpanded {
                store.setGroupRow(row, expanded: false)
            } else if let index = rows.firstIndex(where: { $0.id == row.id }),
                      let parent = rows[..<index].last(where: { $0.depth < row.depth }) {
                store.pickInGroup(parent.id)
            }
            return true
        case 124: // → unfolds
            if let row { store.setGroupRow(row, expanded: true) }
            return true
        case 36, 76: // ↩
            if let row, row.file == nil { store.toggleGroupRow(row) } else { store.focusViewer() }
            return true
        case 53:
            if !store.groupFilter.isEmpty { store.groupFilter = ""; return true }
            return false
        case 51, 117: // ⌫ and ⌦: new files go to the Trash
            store.deleteInGroup(store.groupSelectedFiles())
            return true
        case 49: // Space ticks or unticks the selection
            store.toggleGroupInclusion(store.groupSelectedFiles())
            return true
        default:
            return false
        }
    }

    /// The repository a row is one of.
    private func project(of row: ChangeRow) -> Project? { GroupChangeTree.split(row.id).flatMap { store.project($0.project) } }

    /// Built on the right-click, like a repository's own list's.
    private func rowMenu(_ row: ChangeRow) -> NSMenu {
        let menu = NSMenu()
        let targets = store.groupEditTargets(for: row, in: folder)
        let rollback = targets.map { ($0.project, $0.files.filter(AppStore.canRollback)) }.filter { !$0.1.isEmpty }
        let delete = targets.map { ($0.project, $0.files.filter(AppStore.canDelete)) }.filter { !$0.1.isEmpty }
        let target = project(of: row)
        if let file = row.file, let project = target {
            menu.addItem(ClosureMenuItem(L("Show Diff", "查看差异")) {
                store.pickInGroup(row.id)
                store.focusViewer()
            })
            if file.kind != .untracked, file.kind != .added, file.kind != .conflicted {
                menu.addItem(ClosureMenuItem(L("Show History", "查看历史")) {
                    store.select(project)
                    store.showHistory(path: file.path, in: project)
                })
            }
            store.addCodexItem(to: menu, path: file.path, in: project)
            menu.addItem(.separator())
            addEditItems(rollback: rollback, delete: delete, to: menu)
            addPatchItems(targets, to: menu)
            store.addOpenInEditorItem(to: menu, root: project.url, path: file.path)
            if !project.isRemote {
                menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) {
                    NSWorkspace.shared.activateFileViewerSelecting([project.url.appendingPathComponent(file.path)])
                })
            }
            store.addCopyPathItems(to: menu, paths: [file.path], in: project.url)
            return menu
        }
        addEditItems(rollback: rollback, delete: delete, to: menu)
        addPatchItems(targets, to: menu)
        menu.addItem(ClosureMenuItem(row.isExpanded ? L("Collapse", "折叠") : L("Expand", "展开")) { store.toggleGroupRow(row) })
        menu.addItem(ClosureMenuItem(L("Expand All", "全部展开")) { store.expandAllInGroup(folder) })
        if case .repository = row.kind, let project = target {
            menu.addItem(.separator())
            menu.addItem(ClosureMenuItem(L("Show in Its Own List", "在它自己的列表中查看")) { store.select(project) })
            if !project.isRemote {
                menu.addItem(ClosureMenuItem(L("Reveal in Finder", "在 Finder 中显示")) {
                    NSWorkspace.shared.activateFileViewerSelecting([project.url])
                })
            }
        }
        return menu
    }

    /// "Create Patch…" and "Copy as Patch" (#141): a patch is of one repository.
    private func addPatchItems(_ targets: [(project: Project, files: [FileChange])], to menu: NSMenu) {
        let parts = targets.filter { $0.files.contains(where: PatchFile.takes) }
        guard parts.count == 1 else { return }
        store.addPatchItems(to: menu, .changes(parts[0].files), in: parts[0].project)
        menu.addItem(.separator())
    }

    private func addEditItems(rollback: [(Project, [FileChange])], delete: [(Project, [FileChange])], to menu: NSMenu) {
        let rolled = rollback.reduce(0) { $0 + $1.1.count }, deleted = delete.reduce(0) { $0 + $1.1.count }
        if rolled > 0 {
            menu.addItem(ClosureMenuItem(rolled == 1 ? L("Rollback…", "回滚…") : L("Rollback \(rolled) Files…", "回滚 \(rolled) 个文件…")) {
                store.rollbackInGroup(rollback.map { (project: $0.0, files: $0.1) })
            })
        }
        if deleted > 0 {
            menu.addItem(ClosureMenuItem(deleted == 1 ? L("Delete…", "删除…") : L("Delete \(deleted) Files…", "删除 \(deleted) 个文件…")) {
                store.deleteInGroup(delete.map { (project: $0.0, files: $0.1) })
            })
        }
        if rolled > 0 || deleted > 0 { menu.addItem(.separator()) }
    }
}

/// The bottom of a group's list: what will be committed where, then the message box with the Commit button in it.
struct GroupCommitPanel: View {
    let folder: String
    let members: [Project]
    var columnHeight: CGFloat
    @Environment(AppStore.self) private var store
    @State private var editing = false

    var body: some View {
        @Bindable var settings = store.settings
        let picked = members.map(\.commitTotals).filter { $0.files > 0 }
        let included = picked.reduce(0) { $0 + $1.files }
        let total = members.reduce(0) { $0 + $1.listedFiles.count }
        let partial = picked.reduce(0) { $0 + $1.partial }
        let added = picked.reduce(0) { $0 + $1.added }, deleted = picked.reduce(0) { $0 + $1.deleted }
        let message = Binding(get: { store.groupMessage(folder) }, set: { store.groupMessages[folder] = $0 })
        let canCommit = included > 0 && !store.isGroupCommitting
            && !message.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let ceiling = max(Settings.commitBoxRange.lowerBound, min(Settings.commitBoxRange.upperBound, Double(columnHeight) - 220))
        VStack(alignment: .leading, spacing: 0) {
            HorizontalResizeHandle(height: $settings.commitBoxHeight, range: Settings.commitBoxRange.lowerBound...ceiling, onEnd: { settings.save() })
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Text(summary(included: included, total: total, repositories: picked.count, partial: partial))
                        .font(.ui(size: 11))
                        .foregroundStyle(Color.difText3)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    StatBadge(additions: added, deletions: deleted)
                }
                VStack(spacing: 0) {
                    CommitMessageEditor(text: message,
                                        placeholder: L("Commit message, for every repository", "提交说明，各仓库共用"),
                                        focusToken: store.commitFocusToken,
                                        requestedAt: store.commitFocusRequestedAt,
                                        onSubmit: { store.commitGroup() },
                                        onCancel: { store.focusList() },
                                        onFocusChange: { editing = $0 })
                        .padding(.horizontal, 4)
                        .padding(.top, 5)
                        .frame(maxHeight: .infinity)
                    GenerationStatus(target: .group(folder))
                    HStack(spacing: 8) {
                        Spacer(minLength: 4)
                        if AppEnvironment.canRunAI {
                            GenerateMessageButton(target: .group(folder))
                        }
                        Button { store.commitGroup() } label: {
                            HStack(spacing: 6) {
                                if store.isGroupCommitting {
                                    ProgressView().controlSize(.small).scaleEffect(0.55).frame(width: UI.s(12), height: UI.s(12))
                                }
                                Text(picked.count > 1 ? L("Commit to \(picked.count) Repositories", "提交到 \(picked.count) 个仓库") : L("Commit", "提交"))
                                    .font(.ui(size: 12, weight: .semibold))
                                Text("⌘↩").font(.ui(size: 10, weight: .medium, design: .rounded)).opacity(0.65)
                            }
                            .foregroundStyle(Color.difOnAccent)
                            .padding(.horizontal, 11)
                            .frame(height: UI.s(24))
                            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.difAccent.opacity(canCommit ? 1 : 0.38)))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(!canCommit)
                        .help(help(included: included, message: message.wrappedValue))
                    }
                    .padding(.horizontal, 6)
                    .padding(.top, 4)
                    .padding(.bottom, 6)
                }
                .frame(height: min(settings.commitBoxHeight, ceiling))
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difChip))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(editing ? Color.difAccent.opacity(0.7) : Color.clear, lineWidth: 1.5)
                )
                .contentShape(Rectangle())
                .onTapGesture { store.focusCommitMessage() }
            }
            .padding(.horizontal, 10)
            .padding(.top, 7)
            .padding(.bottom, 10)
        }
    }

    private func summary(included: Int, total: Int, repositories: Int, partial: Int) -> String {
        var text = store.settings.useStagingArea
            ? L("\(included) staged files to commit", "已暂存 \(included) 个文件，将提交")
            : L("\(included) of \(total) files to commit", "将提交 \(included) / \(total) 个文件")
        if repositories > 1 { text += L(" · \(repositories) repositories", " · \(repositories) 个仓库") }
        if partial > 0 { text += L(" · \(partial) in part", " · \(partial) 个部分提交") }
        return text
    }

    private func help(included: Int, message: String) -> String {
        let staging = store.settings.useStagingArea
        if included == 0 { return store.nothingToCommitHint(staging: staging) }
        if message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return L("Write a commit message first", "先写提交说明") }
        return staging ? L("Commit what is staged, in each repository (⌘↩)", "在各个仓库里提交暂存区里的内容 (⌘↩)")
                       : L("Commit the ticked files, in each repository they are in (⌘↩)", "在各自的仓库里提交勾选的文件 (⌘↩)")
    }
}
