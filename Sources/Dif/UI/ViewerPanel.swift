import SwiftUI

/// Hosts the AppKit canvas. The canvas is created once and fed documents imperatively by `ViewerModel`.
struct CanvasHost: NSViewRepresentable {
    var attach: (CodeScrollContainer) -> Void

    func makeNSView(context: Context) -> CodeScrollContainer {
        let container = CodeScrollContainer(frame: .zero)
        attach(container)
        return container
    }

    func updateNSView(_ view: CodeScrollContainer, context: Context) {}
}

/// Hosts the rendered view of a Markdown file (#42). It is made when a Markdown file is first shown as it reads and
/// let go when the viewer shows something else, so that files of other kinds pay nothing for it.
struct MarkdownHost: NSViewRepresentable {
    var settings: Settings
    var width: CGFloat
    var attach: (MarkdownView) -> Void

    func makeNSView(context: Context) -> MarkdownView {
        let dark = NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let view = MarkdownView(theme: MarkdownTheme(dark: dark),
                                metrics: MarkdownMetrics(codeSize: settings.fontSize, codeFamily: settings.codeFontFamily), width: width)
        attach(view)
        return view
    }

    func updateNSView(_ view: MarkdownView, context: Context) {}
}

/// Right column: the diff or file viewer. With no project, all there is of a file's own window.
struct ViewerPanel: View {
    let project: Project?
    @Environment(AppStore.self) private var store

    var body: some View {
        let viewer = store.viewer
        VStack(spacing: 0) {
            ViewerHeader(project: project)
            Rectangle().fill(Color.difHairline).frame(height: 1)
            if viewer.showsConflicts || viewer.showsStagedConflicts, let request = viewer.request, let project, request.root == project.url {
                ConflictBar(project: project, request: request)
            }
            if viewer.findVisible { FindBar() }
            GeometryReader { geometry in
                // A Markdown file can show as it reads (#42): alone, in the place of its text, or beside it.
                let mode = viewer.markdownMode ?? .source
                let width = geometry.size.width
                let rendered = mode == .rendered ? width : mode == .split ? (width / 2).rounded() : 0
                ZStack(alignment: .topLeading) {
                    VStack(spacing: 0) {
                        if let doc = viewer.document, case .text = doc.content, !doc.isPlainFile, mode != .rendered {
                            DocumentTitles(document: doc)
                        }
                        ZStack {
                            // Always mounted, so switching between a diff and an image never rebuilds the canvas.
                            CanvasHost { viewer.attach($0) }
                            overlay(viewer)
                            if let hover = viewer.annotationHover {
                                AnnotationCard(hover: hover, lineHeight: (store.settings.fontSize * 1.5).rounded())
                            }
                        }
                    }
                    .frame(width: mode == .split ? width - rendered : width)
                    if mode != .source {
                        MarkdownHost(settings: store.settings, width: rendered) { viewer.attachMarkdown($0) }
                            .frame(width: rendered)
                            .overlay(alignment: .leading) {
                                if mode == .split { Rectangle().fill(Color.difHairline).frame(width: 1) }
                            }
                            .offset(x: width - rendered)
                    }
                }
            }
        }
        .background(Color.difWindow)
    }

    @ViewBuilder
    private func overlay(_ viewer: ViewerModel) -> some View {
        if viewer.request == nil {
            if let project { ViewerEmptyState(project: project).background(Color.difWindow) } else { Color.difWindow }
        } else if let doc = viewer.document {
            switch doc.content {
            case .image(let old, let new):
                ImageDiffView(old: old, new: new, leftTitle: doc.leftTitle, rightTitle: doc.rightTitle).background(Color.difWindow)
            case .message(let title, let detail):
                EmptyListState(symbol: "doc.questionmark", title: title, detail: detail).background(Color.difWindow)
            case .text:
                let _ = viewer.diffRevision
                if let note = doc.note { DocumentNote(text: note) }
            }
        }
    }
}

/// What there is to say of a comparison without differences, over its text: "Contents are identical".
struct DocumentNote: View {
    let text: String

    var body: some View {
        VStack {
            Text(text)
                .font(.ui(size: 11.5, weight: .medium))
                .foregroundStyle(Color.difText2)
                .padding(.horizontal, 12)
                .padding(.vertical, 5)
                .background(Capsule().fill(Color.difElevated).shadow(color: .black.opacity(0.2), radius: 6, y: 2))
                .padding(.top, 10)
            Spacer()
        }
        .allowsHitTesting(false)
    }
}

/// Over a file git is merging: how many conflicts are left, which version the left side shows, and Mark as Resolved; one
/// that git could write no markers into says how the sides differ instead, and has a button for each. Over one that git
/// takes for resolved while its conflict markers are still in it (D#156): that they are.
private struct ConflictBar: View {
    @Bindable var project: Project
    let request: DiffRequest
    @Environment(AppStore.self) private var store

    var body: some View {
        let isOpen = store.viewer.conflictCount > 0 || store.wholeConflict(request, in: project) != nil
        // In a narrow window the least needed goes first: what the left side shows.
        ViewThatFits(in: .horizontal) {
            row(hasLabel: true, hasPicker: true)
            row(hasLabel: false, hasPicker: true)
            row(hasLabel: false, hasPicker: false)
        }
        .padding(.horizontal, 12)
        .frame(height: UI.s(36))
        .background((isOpen ? Color.orange : Color.difAdded).opacity(0.1))
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difHairline).frame(height: 1) }
    }

    private func row(hasLabel: Bool, hasPicker: Bool) -> some View {
        let count = store.viewer.conflictCount
        let whole = store.wholeConflict(request, in: project)
        let isOpen = count > 0 || whole != nil
        return HStack(spacing: 10) {
            Image(systemName: isOpen ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.ui(size: 12, weight: .semibold))
                .foregroundStyle(isOpen ? Color.orange : Color.difAdded)
            Text(whole.map(title) ?? (count == 0 ? L("No conflicts left", "冲突已全部处理")
                                                 : count == 1 ? L("1 conflict", "1 处冲突") : L("\(count) conflicts", "\(count) 处冲突")))
                .font(.ui(size: 12, weight: .semibold))
                .foregroundStyle(Color.difText)
                .lineLimit(1)
                .layoutPriority(1)
            if store.viewer.offersThreePanes, whole == nil { panesSwitch }
            if request.kind == .conflicted, store.viewer.threeWay != nil {
                if store.shownRegions != [.viewer] {
                    // Three texts beside each other want all the width there is.
                    IconButton(symbol: "arrow.up.left.and.arrow.down.right",
                               help: store.tip(L("Give the Viewer the Whole Window", "让查看器占满窗口"), "view.maximize"), size: 11) {
                        store.toggleMaximizeViewer()
                    }
                }
                Spacer(minLength: 8)
                if count > 0, hasPicker {
                    button(L("Take All from Left", "全部采用左侧"), prominent: false,
                           help: L("Every conflict still open takes the lines of the left side", "还没处理的冲突，全部采用左侧的内容")) {
                        store.viewer.answerOpenConflicts(.ours)
                    }
                    button(L("Take All from Right", "全部采用右侧"), prominent: false,
                           help: L("Every conflict still open takes the lines of the right side", "还没处理的冲突，全部采用右侧的内容")) {
                        store.viewer.answerOpenConflicts(.theirs)
                    }
                }
                button(L("Mark as Resolved", "标记为已解决"), prominent: count == 0) { store.markResolved(request.path, in: project) }
            } else if request.kind == .conflicted {
                if hasLabel { Text(L("Left:", "左侧：")).font(.ui(size: 11.5)).foregroundStyle(Color.difText3).fixedSize() }
                if hasPicker {
                    Picker("", selection: Binding(get: { project.conflictBase }, set: { base in
                        project.conflictBase = base
                        store.syncViewer()
                    })) {
                        ForEach(ConflictBase.allCases, id: \.self) { Text($0.title).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .controlSize(.small)
                    .fixedSize()
                    .help(L("What the left side shows: HEAD’s version, the common ancestor, or the incoming one", "左侧显示的版本：HEAD 的、共同祖先的，或传入的"))
                }
                Spacer(minLength: 8)
                if whole != nil {
                    button(L("Keep HEAD’s", "保留 HEAD 的"), prominent: false) { store.takeSide(.ours, path: request.path, in: project) }
                    button(L("Take Incoming", "采用传入的"), prominent: false) { store.takeSide(.theirs, path: request.path, in: project) }
                } else {
                    button(L("Mark as Resolved", "标记为已解决"), prominent: count == 0) { store.markResolved(request.path, in: project) }
                }
            } else {
                Text(request.isStaged
                     ? L("Staged with the conflict markers still in it. Unstage it to resolve them here.", "暂存时冲突标记还在文件里，取消暂存后可以在这里解决")
                     : L("git takes this file for resolved, but the conflict markers are still in it", "git 已把这个文件当作解决了，但冲突标记还在里面"))
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if request.isStaged {
                    button(L("Unstage", "取消暂存"), prominent: false) { store.unstageToResolve(request.path, in: project) }
                }
            }
        }
    }

    /// Three panes, with the result between the two sides (#178), or two.
    private var panesSwitch: some View {
        Picker("", selection: Binding(get: { store.viewer.threeWay != nil }, set: { store.showThreePanes($0) })) {
            Text(L("3 Panes", "三栏")).tag(true)
            Text(L("2 Panes", "两栏")).tag(false)
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .controlSize(.small)
        .fixedSize()
        .help(L("Three panes: the current branch, the result, and the branch being merged in. Two: one version and the file with git’s markers",
                "三栏：当前分支、合并结果、合并进来的分支。两栏：一个版本，和带冲突标记的文件"))
    }

    /// What clashed, for a file without conflict markers.
    private func title(_ sides: ConflictSides) -> String {
        switch (sides.ours, sides.theirs) {
        case (true, true): return L("Changed on both sides", "两边都改了这个文件")
        case (true, false): return L("Not on the incoming side", "传入的一边没有这个文件")
        case (false, true): return L("Not in HEAD", "HEAD 没有这个文件")
        case (false, false): return L("Not on either side", "两边都没有这个文件")
        }
    }

    private func button(_ title: String, prominent: Bool, help: String = "", action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.ui(size: 11.5, weight: .semibold))
                .foregroundStyle(prominent ? Color.difOnAccent : Color.difText)
                .padding(.horizontal, 10)
                .frame(height: UI.s(24))
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(prominent ? Color.difAccent : Color.difText.opacity(0.1)))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
        .help(help)
    }
}

private struct ViewerHeader: View {
    let project: Project?
    @Environment(AppStore.self) private var store

    /// How much a narrow column leaves out, least needed first: the counts, then the view toggles (they have
    /// shortcuts and menu items), then the rest of the diff's buttons, then the file's name and finding. The switches
    /// for the parts of the window stay as long as they can, since they are what makes room; at the last they fold
    /// into one button.
    private enum Shed: Int, Comparable {
        case nothing, counts, toggles, buttons, name
        static func < (a: Shed, b: Shed) -> Bool { a.rawValue < b.rawValue }
    }

    /// Two or more files open (#120): the header's line is their tabs, and the one on screen's path and counts go on a
    /// line under it. With one on screen, the header is as it always was; one kept open but not on screen (the lists
    /// picked nothing) shows as a tab, to come back to.
    private var tabbed: Project? {
        guard let project else { return nil }
        let tabs = project.viewerTabs
        guard tabs.count > 1 || (tabs.count == 1 && project.activeTabID == nil) else { return nil }
        return project
    }

    var body: some View {
        let tabbed = self.tabbed
        VStack(spacing: 0) {
            // Rather than run past the column's edge, which pushed the terminals sideways with it.
            ViewThatFits(in: .horizontal) {
                row(shedding: .nothing, tabs: tabbed)
                row(shedding: .counts, tabs: tabbed)
                row(shedding: .toggles, tabs: tabbed)
                row(shedding: .buttons, tabs: tabbed)
                if store.hostsSwitches(.viewer) {
                    // The last resort: whatever does not fit is cut off at the left, so the layout button stays.
                    row(shedding: .name, tabs: tabbed)
                        .frame(minWidth: 0, maxWidth: .infinity, alignment: .trailing)
                        .clipped()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, leadingInset)
            .padding(.trailing, 10)
            .frame(height: store.titlebarHeight)
            .background { if store.isAtTop(.viewer) { WindowDragArea() } }
            if tabbed != nil, store.viewer.request != nil {
                TabDetailLine()
                    .padding(.horizontal, 14)
                    .frame(height: UI.s(24))
            }
        }
    }

    private func row(shedding shed: Shed, tabs: Project?) -> some View {
        let viewer = store.viewer
        return HStack(spacing: 8) {
            if let tabs {
                ViewerTabStrip(project: tabs)
                    // Asks for little: the buttons are what the header sheds by, and the tabs scroll in what is left.
                    .frame(minWidth: UI.s(90), idealWidth: UI.s(90), maxWidth: .infinity, alignment: .leading)
            } else if let request = viewer.request {
                FileIcon(path: request.path, size: 13)
                if shed != .name {
                    PathLabel(request: request, milliseconds: viewer.loadMilliseconds, standalone: viewer.isStandalone)
                }
                if viewer.isDirty {
                    // Typed and not yet written; it goes to the file a moment after typing stops.
                    Circle()
                        .fill(Color.difText2)
                        .frame(width: UI.s(7), height: UI.s(7))
                        .help(L("Not saved yet · saved when you pause, or with ⌘S", "尚未写入 · 停止输入片刻后自动保存，或按 ⌘S"))
                }
                if let reason = viewer.readOnlyReason, shed != .name {
                    HStack(spacing: 3) {
                        Image(systemName: "lock.fill").font(.ui(size: 9))
                        Text(reason).font(.ui(size: 10.5))
                    }
                    .foregroundStyle(Color.difText3)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Capsule().fill(Color.difText3.opacity(0.12)))
                    .lineLimit(1)
                    .fixedSize()
                }
                if let doc = viewer.document, case .text = doc.content, !doc.isPlainFile, doc.threeWay == nil, shed != .name {
                    // The diff of text being edited changes in place; this follows it.
                    let _ = viewer.diffRevision
                    StatBadge(additions: doc.additions, deletions: doc.deletions)
                    if viewer.hunkCount > 0, shed < .counts {
                        Text(differenceLabel(viewer))
                            .font(.ui(size: 11))
                            .foregroundStyle(Color.difText3)
                            .lineLimit(1)
                            .fixedSize()
                    }
                }
            } else if let project {
                Text(project.name).font(.ui(size: 13, weight: .medium)).foregroundStyle(Color.difText2)
            }
            if tabs == nil { Spacer(minLength: 8) }
            if viewer.request != nil {
                // Closes the file on screen (#87), as the terminal's × closes its tab; with tabs, their own × do, and in a
                // window of its own, that window's.
                if tabs == nil, !store.hasNoProjects {
                    IconButton(symbol: "xmark", help: store.tip(L("Close File", "关闭文件"), "view.closeFile"), size: 11) {
                        store.closeViewerFile()
                    }
                }
                if let mode = viewer.markdownMode, shed < .buttons {
                    // How a Markdown file shows (#42): its text, both, or as it reads.
                    IconButton(symbol: "chevron.left.forwardslash.chevron.right", help: L("Markdown Source", "Markdown 源码"),
                               isActive: mode == .source, size: 11.5) { viewer.setMarkdownMode(.source) }
                    IconButton(symbol: "rectangle.split.2x1.fill", help: L("Source and Rendered Side by Side", "源码与渲染并排"),
                               isActive: mode == .split, size: 12.5) { viewer.setMarkdownMode(.split) }
                    IconButton(symbol: "doc.richtext", help: { let keys = store.shortcutLabel("view.markdown"); return keys.isEmpty ? L("Rendered · edit as it reads", "渲染视图 · 所见即所得地编辑") : L("Rendered · edit as it reads (\(keys) switches)", "渲染视图 · 所见即所得地编辑（\(keys) 切换）") }(),
                               isActive: mode == .rendered, size: 12.5) { viewer.setMarkdownMode(.rendered) }
                    IconButton(symbol: "list.bullet.indent", help: store.tip(L("Outline", "大纲"), "nav.outline"), size: 12.5) { store.present(.outline) }
                    Divider().frame(height: 14)
                }
                let showsCode = viewer.markdownMode != .rendered
                if viewer.isTextDocument, viewer.document?.isPlainFile == false, shed < .buttons {
                    IconButton(symbol: "arrow.up", help: store.tip(L("Previous Difference", "上一处差异"), "nav.prevDiff")) { viewer.stepDifference(-1) }
                    IconButton(symbol: "arrow.down", help: store.tip(L("Next Difference", "下一处差异"), "nav.nextDiff")) { viewer.stepDifference(1) }
                    // Three panes (#178) are neither unified nor folded, nor do lines wrap in them.
                    if shed < .toggles, showsCode, viewer.threeWay == nil {
                        Divider().frame(height: 14)
                        // The view that shows; a click changes to the other (D#156).
                        let unified = store.settings.unified
                        IconButton(symbol: unified ? "rectangle.grid.1x2" : "rectangle.split.2x1",
                                   help: store.tip(unified ? L("Unified · click for side by side", "合并视图 · 点击切换为并排")
                                                           : L("Side by side · click for unified", "并排视图 · 点击切换为合并"), "view.unified")) {
                            viewer.toggleUnified()
                        }
                        IconButton(symbol: "space", help: store.tip(L("Ignore Whitespace", "忽略空白差异"), "view.whitespace"), isActive: store.settings.ignoreWhitespace) {
                            viewer.toggleWhitespace()
                        }
                    }
                    Divider().frame(height: 14)
                }
                if viewer.isTextDocument, shed < .buttons, showsCode, viewer.threeWay == nil {
                    // Of what one of Codex's turns changed (#206) only those lines are there.
                    if viewer.isDiff, viewer.document?.right.numbers == nil {
                        IconButton(symbol: "arrow.down.and.line.horizontal.and.arrow.up",
                                   help: L("Collapse Unchanged Lines", "折叠未变更的行"), isActive: store.settings.foldUnchanged, size: 12.5) {
                            viewer.toggleFolding()
                        }
                    }
                    IconButton(symbol: "arrow.turn.down.left", help: L("Soft-Wrap Lines", "自动换行"), isActive: store.settings.wrapLines, size: 12.5) {
                        viewer.toggleWrap()
                    }
                }
                if viewer.isTextDocument, shed < .buttons, showsCode, !store.hasNoProjects, viewer.threeWay == nil {
                    let available = viewer.annotating || viewer.canAnnotate
                    IconButton(symbol: "person.text.rectangle", help: L("Annotate with Git Blame", "逐行追溯 (Blame)：每行最后由谁在何时修改"),
                               isActive: viewer.annotating, size: 12.5) {
                        viewer.toggleAnnotate()
                    }
                    .disabled(!available)
                    .opacity(available ? 1 : 0.35)
                    .overlay(alignment: .bottomTrailing) {
                        if viewer.isBlaming {
                            ProgressView().controlSize(.mini).scaleEffect(0.5).offset(x: 3, y: 3).allowsHitTesting(false)
                        }
                    }
                }
                if shed != .name {
                    IconButton(symbol: "magnifyingglass", help: L("Find in File (⌘F)", "在文件中查找 (⌘F)"), isActive: viewer.findVisible) {
                        if viewer.findVisible { viewer.hideFind() } else { viewer.showFind() }
                    }
                    if !store.hasNoProjects || store.canShowInProject { Divider().frame(height: 14) }
                }
            }
            // From a file's own window to its repository in the main one.
            if store.canShowInProject {
                let help = store.tip(L("Its changes and history, in the main window", "在主窗口里看它的改动和历史"), AppStore.showInProjectCommand)
                if shed == .nothing {
                    LabelButton(symbol: "sidebar.left", title: AppStore.showInProjectTitle, help: help) { store.showInProject() }
                } else {
                    IconButton(symbol: "sidebar.left", help: AppStore.showInProjectTitle + " · " + help) { store.showInProject() }
                }
            }
            // What the window shows, and the floor plan it lies by (#43): here while the viewer shows.
            if store.hostsSwitches(.viewer) {
                LayoutSwitches()
            }
        }
    }

    /// Leave room for the traffic lights when this header is the leftmost thing in the window.
    private var leadingInset: CGFloat {
        store.isUnderTrafficLights(.viewer) ? max(14, store.trafficLightsRoom + 6) : 14
    }
}

private struct PathLabel: View {
    var request: DiffRequest
    /// The time taken to load, diff and highlight the file: in the path's tooltip, not in the header, where it was a
    /// number that changed with every file.
    var milliseconds: Double = 0
    /// A file on its own: its folder is where it is on the disk.
    var standalone = false

    var body: some View {
        let name = (request.path as NSString).lastPathComponent
        let directory = standalone ? (request.root.appendingPathComponent(request.path).deletingLastPathComponent().path as NSString).abbreviatingWithTildeInPath
                                   : (request.path as NSString).deletingLastPathComponent
        HStack(spacing: 6) {
            Text(name)
                .font(.ui(size: 13, weight: .semibold))
                .foregroundStyle(Color.status(request.kind))
                .lineLimit(1)
                .layoutPriority(2)
            if let hash = revision {
                // The file as a commit has it (#119): "Cart.kt @ c90b9f8".
                Text("@ " + String(hash.prefix(7)))
                    .font(.ui(size: 11.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(1)
                    .fixedSize()
                    .layoutPriority(2)
            }
            // These two give way: asking for no width of their own, a long path never makes the header shed buttons.
            if let old = request.oldPath, old != request.path {
                Text("← " + (old as NSString).lastPathComponent)
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText3)
                    .lineLimit(1)
                    .frame(minWidth: 0, idealWidth: 0, alignment: .leading)
            }
            if !directory.isEmpty {
                Text(directory)
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .frame(minWidth: 0, idealWidth: 0, alignment: .leading)
            }
        }
        .help(tooltip)
    }

    private var revision: String? {
        if case .revision(let hash) = request.source { return hash }
        return nil
    }

    private var tooltip: String {
        var path = standalone ? request.root.appendingPathComponent(request.path).path
                              : request.oldPath.map { "\($0) → \(request.path)" } ?? request.path
        if let hash = revision {
            path += "\n" + L("As commit \(hash.prefix(7)) has it · read-only", "提交 \(hash.prefix(7)) 里的版本 · 只读")
        }
        guard milliseconds > 0 else { return path }
        let ms = String(format: "%.0f", milliseconds)
        return path + "\n" + L("Loaded in \(ms) ms", "加载用时 \(ms) ms")
    }
}

/// Under the tabs (#120): where the file on screen is, and its counts, as the header's line shows them without tabs.
private struct TabDetailLine: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        let viewer = store.viewer
        HStack(spacing: 8) {
            if let request = viewer.request {
                let directory = (request.path as NSString).deletingLastPathComponent
                if let old = request.oldPath, old != request.path {
                    Text("← " + (old as NSString).lastPathComponent)
                        .font(.ui(size: 11.5))
                        .foregroundStyle(Color.difText3)
                        .lineLimit(1)
                        .frame(minWidth: 0, idealWidth: 0, alignment: .leading)
                }
                Text(directory.isEmpty ? request.path : directory)
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .frame(minWidth: 0, alignment: .leading)
                    .help(request.oldPath.map { "\($0) → \(request.path)" } ?? request.path)
                if let reason = viewer.readOnlyReason {
                    HStack(spacing: 3) {
                        Image(systemName: "lock.fill").font(.ui(size: 9))
                        Text(reason).font(.ui(size: 10.5))
                    }
                    .foregroundStyle(Color.difText3)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(Capsule().fill(Color.difText3.opacity(0.12)))
                    .lineLimit(1)
                    .fixedSize()
                }
                if let doc = viewer.document, case .text = doc.content, !doc.isPlainFile, doc.threeWay == nil {
                    let _ = viewer.diffRevision
                    StatBadge(additions: doc.additions, deletions: doc.deletions)
                    if viewer.hunkCount > 0 {
                        Text(differenceLabel(viewer))
                            .font(.ui(size: 11))
                            .foregroundStyle(Color.difText3)
                            .lineLimit(1)
                            .fixedSize()
                    }
                }
            }
            Spacer(minLength: 0)
        }
    }
}

/// How far through the differences the diff is: "第 1 / 6 处差异".
@MainActor func differenceLabel(_ viewer: ViewerModel) -> String {
    let total = viewer.hunkCount
    if let focused = viewer.focusedHunk {
        return L("\(focused + 1) of \(total) differences", "第 \(focused + 1) / \(total) 处差异")
    }
    return total == 1 ? L("1 difference", "1 处差异") : L("\(total) differences", "\(total) 处差异")
}

/// The files open above the viewer (#120), in a row that scrolls sideways when they do not fit; the one on screen is
/// kept in view.
private struct ViewerTabStrip: View {
    let project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        let tabs = project.viewerTabs
        let names = ViewerTab.names(tabs)
        let active = project.activeTabID
        ScrollViewReader { proxy in
            // When they fit, a row of their own; else they scroll sideways, and one cut off at the end fades out there.
            ViewThatFits(in: .horizontal) {
                row(tabs, names, active).fixedSize()
                ScrollView(.horizontal, showsIndicators: false) { row(tabs, names, active) }
                    .mask(HStack(spacing: 0) {
                        Rectangle()
                        LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: UI.s(16))
                    })
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onAppear { if let active { proxy.scrollTo(active) } }
            .onChange(of: active) { _, id in
                guard let id else { return }
                withAnimation(.easeOut(duration: 0.15)) { proxy.scrollTo(id) }
            }
        }
    }

    private func row(_ tabs: [ViewerTab], _ names: [UUID: (name: String, folder: String?)], _ active: UUID?) -> some View {
        HStack(spacing: 2) {
            ForEach(tabs) { tab in
                ViewerTabItem(project: project, tab: tab, name: names[tab.id] ?? ((tab.request.path as NSString).lastPathComponent, nil),
                              isActive: tab.id == active)
                    .id(tab.id)
            }
        }
        .padding(.vertical, 2)
    }
}

private struct ViewerTabItem: View {
    let project: Project
    let tab: ViewerTab
    let name: (name: String, folder: String?)
    let isActive: Bool
    @Environment(AppStore.self) private var store
    @State private var hovering = false
    @State private var closeHovering = false

    var body: some View {
        let dirty = isActive && store.viewer.isDirty
        Button { store.activateTab(tab.id, in: project) } label: {
            HStack(spacing: 5) {
                FileIcon(path: tab.request.path, size: 12)
                Text(name.name)
                    .font(.ui(size: 12, weight: isActive ? .semibold : .medium))
                    // The preview tab, which the next file picked replaces, as an editor writes it.
                    .italic(!tab.pinned)
                    .foregroundStyle(Color.status(tab.request.kind))
                    .lineLimit(1)
                if let hash = tab.commit {
                    Text("@ " + String(hash.prefix(7)))
                        .font(.ui(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(Color.difText2)
                        .lineLimit(1)
                }
                if let folder = name.folder {
                    Text(folder)
                        .font(.ui(size: 11))
                        .foregroundStyle(Color.difText3)
                        .lineLimit(1)
                        .truncationMode(.head)
                }
                // The ×'s room; the button lies over it.
                Color.clear.frame(width: UI.s(16), height: UI.s(16))
            }
            .fixedSize()
            .padding(.leading, 9)
            .padding(.trailing, 4)
            .frame(height: UI.s(26))
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(isActive ? Color.difSelection : (hovering ? Color.difHover : Color.clear)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .trailing) { closeButton(dirty: dirty).padding(.trailing, 4) }
        // A double-click keeps the preview tab open; the middle button closes a tab.
        .overlay { TabClickCatcher(onDouble: { store.pinTab(tab.id, in: project) }, onMiddle: { store.closeTab(tab.id, in: project) }) }
        .onHover { hovering = $0 }
        .help(tooltip)
        .contextMenu { menu }
    }

    @ViewBuilder private func closeButton(dirty: Bool) -> some View {
        let shows = isActive || hovering
        Button { store.closeTab(tab.id, in: project) } label: {
            Group {
                if dirty && !closeHovering {
                    // Typed and not yet written: the dot takes the ×'s place, as an editor shows it.
                    Circle().fill(Color.difText2).frame(width: UI.s(7), height: UI.s(7))
                } else {
                    Image(systemName: "xmark")
                        .font(.ui(size: 8.5, weight: .bold))
                        .foregroundStyle(closeHovering ? Color.difText : Color.difText2)
                }
            }
            .frame(width: UI.s(16), height: UI.s(16))
            .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(closeHovering ? Color.difText.opacity(0.1) : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { closeHovering = $0 }
        .opacity(shows || dirty ? 1 : 0)
        .allowsHitTesting(shows || dirty)
        .help(dirty ? L("Not saved yet · saved when you pause, or with ⌘S", "尚未写入 · 停止输入片刻后自动保存，或按 ⌘S")
                    : store.tip(L("Close", "关闭"), "view.closeFile"))
    }

    private var tooltip: String {
        var lines = [tab.request.oldPath.map { "\($0) → \(tab.request.path)" } ?? tab.request.path]
        if case .revision(let hash) = tab.request.source {
            lines.append(L("As commit \(hash.prefix(7)) has it · read-only", "提交 \(hash.prefix(7)) 里的版本 · 只读"))
        } else if case .commit(let hash, _) = tab.request.source {
            lines.append(L("Its change in commit \(hash.prefix(7))", "提交 \(hash.prefix(7)) 里的改动"))
        }
        if !tab.pinned {
            lines.append(L("Preview · the next file picked takes its place; double-click to keep it open",
                           "预览 · 下一个选中的文件会替换它；双击即可固定"))
        }
        // The time taken to load the file on screen, as the file name's tooltip has it with no tabs.
        if isActive, store.viewer.loadMilliseconds > 0 {
            let ms = String(format: "%.0f", store.viewer.loadMilliseconds)
            lines.append(L("Loaded in \(ms) ms", "加载用时 \(ms) ms"))
        }
        return lines.joined(separator: "\n")
    }

    @ViewBuilder private var menu: some View {
        Button(L("Close", "关闭")) { store.closeTab(tab.id, in: project) }
        Button(L("Close Others", "关闭其他标签页")) { store.closeOtherTabs(tab.id, in: project) }
            .disabled(project.viewerTabs.count < 2)
        Button(L("Close Tabs to the Right", "关闭右侧标签页")) { store.closeTabsToTheRight(tab.id, in: project) }
            .disabled(project.viewerTabs.last?.id == tab.id)
        Button(L("Close All", "关闭所有标签页")) { store.closeAllTabs(in: project) }
        Divider()
        if tab.pinned {
            Button(L("Make Preview", "取消固定")) { store.unpinTab(tab.id, in: project) }
        } else {
            Button(L("Keep Open", "固定")) { store.pinTab(tab.id, in: project) }
        }
        Divider()
        Button(L("Copy Path", "复制路径")) { store.copyPaths([tab.request.path], in: tab.request.root) }
        Button(L("Copy Relative Path", "复制相对路径")) { store.copyPaths([tab.request.path]) }
        Button(L("Select in File Tree", "在文件树中定位")) { store.revealTabInTree(tab, in: project) }
    }
}

/// Over a tab: takes a double-click and the middle button, and lets every other click through to the tab.
private struct TabClickCatcher: NSViewRepresentable {
    var onDouble: () -> Void
    var onMiddle: () -> Void

    func makeNSView(context: Context) -> Catcher { Catcher() }

    func updateNSView(_ view: Catcher, context: Context) {
        view.onDouble = onDouble
        view.onMiddle = onMiddle
    }

    final class Catcher: NSView {
        var onDouble: (() -> Void)?
        var onMiddle: (() -> Void)?

        override func hitTest(_ point: NSPoint) -> NSView? {
            guard frame.contains(point), let event = NSApp.currentEvent else { return nil }
            switch event.type {
            case .otherMouseDown, .otherMouseUp: return self
            case .leftMouseDown where event.clickCount == 2: return self
            default: return nil
            }
        }

        override func mouseDown(with event: NSEvent) {
            if event.clickCount == 2 { onDouble?() }
        }

        override func otherMouseDown(with event: NSEvent) {}

        override func otherMouseUp(with event: NSEvent) {
            if event.buttonNumber == 2 { onMiddle?() }
        }
    }
}

/// The commit of the line under the pointer in the Annotate column: what it was, who made it and when.
/// Placed under the line, beside the column; it never takes the pointer, so moving along the column stays smooth.
private struct AnnotationCard: View {
    var hover: AnnotationHover
    var lineHeight: CGFloat

    var body: some View {
        GeometryReader { proxy in
            let width = min(UI.s(360), max(200, proxy.size.width - 24))
            let height = UI.s(96)
            let x = min(max(8, hover.anchor.x + 4), max(8, proxy.size.width - width - 8))
            let below = hover.anchor.y + lineHeight + 4
            let y = below + height > proxy.size.height ? max(4, hover.anchor.y - height - 4) : below
            card
                .frame(width: width, alignment: .leading)
                .offset(x: x, y: y)
        }
        .allowsHitTesting(false)
    }

    private var card: some View {
        let entry = hover.entry
        return VStack(alignment: .leading, spacing: 5) {
            Text(entry.summary.isEmpty ? entry.shortHash : entry.summary)
                .font(.ui(size: 12.5, weight: .semibold))
                .foregroundStyle(Color.difText)
                .lineLimit(3)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 5) {
                Text(entry.author).lineLimit(1)
                Text("·")
                Text(entry.date.formatted(date: .abbreviated, time: .shortened)).lineLimit(1)
                Text("(" + entry.date.formatted(.relative(presentation: .named)) + ")").lineLimit(1)
            }
            .font(.ui(size: 11))
            .foregroundStyle(Color.difText2)
            HStack(spacing: 6) {
                Text(entry.shortHash).font(.code(10.5)).foregroundStyle(Color.difAccent)
                Text(L("Click to show this commit", "点击查看这个提交")).font(.ui(size: 10.5)).foregroundStyle(Color.difText3)
            }
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 9)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Color.difElevated)
                .shadow(color: .black.opacity(0.25), radius: 10, y: 3)
        )
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.difHairline, lineWidth: 1))
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// The titles of a document, which follow edits to it and git's count of its lines.
private struct DocumentTitles: View {
    let document: DiffDocument
    @Environment(AppStore.self) private var store

    var body: some View {
        let _ = store.viewer.diffRevision
        if let threeWay = document.threeWay {
            let titles = store.mergeTitles(threeWay)
            ThreePaneTitles(left: titles.left, middle: titles.middle, right: titles.right,
                            dividerX: store.viewer.dividerX, incomingX: store.viewer.incomingX)
        } else {
            let titles = store.titlesOnScreen(document)
            PaneTitles(left: titles.left, right: titles.right, unified: store.settings.unified, dividerX: store.viewer.dividerX)
        }
    }
}

/// The names above the three panes of a file in conflict (#178): each over its own, wherever the lines between them are.
private struct ThreePaneTitles: View {
    var left: String
    var middle: String
    var right: String
    var dividerX: CGFloat?
    var incomingX: CGFloat?

    var body: some View {
        GeometryReader { geometry in
            // Before the canvas has said where they are, thirds.
            let first = dividerX ?? (geometry.size.width / 3).rounded()
            let second = max(first + 44, incomingX ?? (geometry.size.width * 2 / 3).rounded())
            HStack(spacing: 0) {
                PaneTitles.label(left).frame(width: max(0, first), alignment: .leading)
                Spacer().frame(width: 44)
                PaneTitles.label(middle).frame(width: max(0, second - first - 44), alignment: .leading)
                Spacer().frame(width: 44)
                PaneTitles.label(right).frame(maxWidth: .infinity, alignment: .leading)
                Spacer().frame(width: 12)
            }
            .frame(width: geometry.size.width, height: geometry.size.height, alignment: .leading)
        }
        .frame(height: UI.s(22))
        .background(Color.difWindow)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difHairline.opacity(0.6)).frame(height: 1) }
    }
}

/// Revision labels above each pane.
struct PaneTitles: View {
    var left: String
    var right: String
    var unified: Bool
    /// Where the left side ends, as the canvas lays it out (the user can drag it); nil puts it in the middle.
    var dividerX: CGFloat?

    var body: some View {
        HStack(spacing: 0) {
            if unified {
                Self.label("\(left) → \(right)")
                Spacer()
            } else if let dividerX {
                Self.label(left).frame(width: max(0, dividerX), alignment: .leading)
                Spacer().frame(width: 44)
                Self.label(right).frame(maxWidth: .infinity, alignment: .leading)
                Spacer().frame(width: 12)
            } else {
                Self.label(left).frame(maxWidth: .infinity, alignment: .leading)
                Spacer().frame(width: 44)
                Self.label(right).frame(maxWidth: .infinity, alignment: .leading)
                Spacer().frame(width: 12)
            }
        }
        .frame(height: UI.s(22))
        .background(Color.difWindow)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difHairline.opacity(0.6)).frame(height: 1) }
    }

    static func label(_ text: String) -> some View {
        Text(text)
            .font(.ui(size: 10.5, weight: .medium))
            .foregroundStyle(Color.difText3)
            .padding(.horizontal, 12)
            .lineLimit(1)
    }
}

struct FindBar: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        @Bindable var viewer = store.viewer
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").font(.ui(size: 12)).foregroundStyle(Color.difText3)
            SearchField(text: $viewer.findQuery, placeholder: L("Find in file", "在文件中查找"),
                        font: .systemFont(ofSize: 13 * UI.scale), focusToken: viewer.findFocusToken,
                        onMove: { viewer.stepFind($0 > 0 ? 1 : -1) },
                        onSubmit: { viewer.stepFind(NSEvent.modifierFlags.contains(.shift) ? -1 : 1) },
                        onCancel: { viewer.hideFind() })
                .frame(height: UI.s(20))
            Text(viewer.findQuery.isEmpty ? "" : (viewer.findCount == 0 ? L("No results", "无结果") : "\(viewer.findIndex)/\(viewer.findCount)"))
                .font(.ui(size: 11, design: .rounded))
                .foregroundStyle(viewer.findCount == 0 ? Color.difRemoved : Color.difText3)
                .fixedSize()
            IconButton(symbol: "chevron.up", help: L("Previous (⇧⌘G)", "上一个 (⇧⌘G)"), size: 11) { viewer.stepFind(-1) }
            IconButton(symbol: "chevron.down", help: L("Next (⌘G)", "下一个 (⌘G)"), size: 11) { viewer.stepFind(1) }
            IconButton(symbol: "xmark", help: L("Close (Esc)", "关闭 (Esc)"), size: 11) { viewer.hideFind() }
        }
        .padding(.horizontal, 12)
        .frame(height: UI.s(34))
        .background(Color.difPanel)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.difHairline).frame(height: 1) }
        .onChange(of: viewer.findQuery) { _, _ in viewer.runFind(reveal: true) }
    }
}

/// Shown when nothing is open: the shortcuts worth knowing, as in an empty IntelliJ editor.
private struct ViewerEmptyState: View {
    let project: Project
    @Environment(AppStore.self) private var store

    var body: some View {
        // The keys as they are now, the user's own included (#74); one with none is left out.
        let next = store.shortcutLabel("nav.nextDiff"), previous = store.shortcutLabel("nav.prevDiff")
        let hints: [(String, String)] = [
            (L("Search Everywhere", "随处搜索"), L("Double ⇧", "双击 ⇧")),
            (L("Go to File", "查找文件"), store.shortcutLabel("nav.file")),
            (L("Find in Files", "在文件中查找"), store.shortcutLabel("nav.findInPath")),
            (L("Recent Files", "最近的文件"), store.shortcutLabel("nav.recent")),
            (L("Next / Previous Difference", "下一处 / 上一处差异"), next.isEmpty || previous.isEmpty ? "" : "\(next) / \(previous)"),
            (L("Git Log", "提交历史"), store.shortcutLabel("view.log")),
        ].filter { !$0.1.isEmpty }
        let clean = project.hasLoaded && project.listed.isEmpty && project.tab == .changes
        // A tall terminal can leave little room: the shortcuts go first, then the "clean" badge.
        ViewThatFits(in: .vertical) {
            content(clean: clean, hints: hints)
            content(clean: clean, hints: [])
            Color.clear
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func content(clean: Bool, hints: [(String, String)]) -> some View {
        VStack(spacing: 22) {
            if clean {
                VStack(spacing: 8) {
                    Image(systemName: "checkmark.seal.fill")
                        .font(.ui(size: 34))
                        .foregroundStyle(Color.difAdded.opacity(0.85))
                    Text(project.leftOut > 0 ? L("No changes in this folder", "这个文件夹里没有改动") : L("Working tree clean", "工作区很干净"))
                        .font(.ui(size: 15, weight: .medium))
                        .foregroundStyle(Color.difText2)
                }
            }
            if !hints.isEmpty {
                Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 9) {
                    ForEach(hints, id: \.0) { hint in
                        GridRow {
                            Text(hint.0).font(.ui(size: 13)).foregroundStyle(Color.difText2)
                            KeyCaps(shortcut: hint.1, size: 12)
                        }
                    }
                }
            }
        }
        .padding(.vertical, 8)
    }
}

/// Before/after for image files.
private struct ImageDiffView: View {
    var old: Data?
    var new: Data?
    var leftTitle: String
    var rightTitle: String

    var body: some View {
        HStack(spacing: 16) {
            if let old { ImagePane(data: old, title: leftTitle.isEmpty ? L("Before", "之前") : leftTitle, tint: Color.difRemoved) }
            if let new { ImagePane(data: new, title: rightTitle.isEmpty ? L("Current", "当前") : rightTitle, tint: Color.difAdded) }
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct ImagePane: View {
    var data: Data
    var title: String
    var tint: Color

    var body: some View {
        let image = NSImage(data: data)
        let pixels: CGSize = {
            guard let rep = image?.representations.first, rep.pixelsWide > 0, rep.pixelsHigh > 0 else { return .zero }
            return CGSize(width: rep.pixelsWide, height: rep.pixelsHigh)
        }()
        VStack(spacing: 10) {
            GeometryReader { proxy in
                // Fit the pane, but never magnify beyond 4x: icons stay inspectable, nothing turns to mush.
                let fit = pixels == .zero ? 1 : min((proxy.size.width - 24) / pixels.width, (proxy.size.height - 24) / pixels.height)
                let scale = max(0.01, min(fit, 4))
                ZStack {
                    Checkerboard()
                    if let image, pixels != .zero {
                        Image(nsImage: image)
                            .resizable()
                            .interpolation(scale > 1 ? .none : .high)
                            .frame(width: pixels.width * scale, height: pixels.height * scale)
                    } else {
                        Text(L("Cannot preview this image", "无法预览该图片")).font(.ui(size: 12)).foregroundStyle(Color.difText3)
                    }
                }
                .frame(width: proxy.size.width, height: proxy.size.height)
                .overlay(alignment: .bottomTrailing) {
                    if pixels != .zero {
                        Text("\(Int((scale * 100).rounded()))%")
                            .font(.ui(size: 10.5, weight: .medium, design: .rounded))
                            .foregroundStyle(Color.difText2)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(Color.difElevated.opacity(0.9)))
                            .padding(8)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint.opacity(0.5), lineWidth: 1))
            HStack(spacing: 8) {
                Text(title).font(.ui(size: 12, weight: .semibold)).foregroundStyle(tint)
                if pixels != .zero {
                    Text("\(Int(pixels.width)) × \(Int(pixels.height))")
                }
                Text(data.count.byteSizeString)
            }
            .font(.ui(size: 11.5, design: .rounded))
            .foregroundStyle(Color.difText2)
        }
    }
}

/// The transparency grid behind an image. A pattern colour on a bare layer: the compositor
/// tiles one 20 pt image, so the grid costs no backing store however large the pane is.
private struct Checkerboard: NSViewRepresentable {
    final class PatternView: NSView {
        override var wantsUpdateLayer: Bool { true }

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            NotificationCenter.default.addObserver(self, selector: #selector(schemeChanged), name: .difSchemeChanged, object: nil)
        }

        required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

        @objc private func schemeChanged() { needsDisplay = true }

        override func updateLayer() {
            // Colours are resolved to concrete values here so the grid follows light/dark and scheme changes.
            var base = CGColor(gray: 0.5, alpha: 1), check = CGColor(gray: 0.6, alpha: 1)
            effectiveAppearance.performAsCurrentDrawingAppearance {
                base = Palette.panel.cgColor
                check = Palette.hover.cgColor
            }
            let cell = 10, scale = 2
            let side = cell * 2 * scale
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                  let ctx = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
            ctx.setFillColor(base)
            ctx.fill(CGRect(x: 0, y: 0, width: side, height: side))
            ctx.setFillColor(check)
            ctx.fill(CGRect(x: 0, y: 0, width: cell * scale, height: cell * scale))
            ctx.fill(CGRect(x: cell * scale, y: cell * scale, width: cell * scale, height: cell * scale))
            guard let tile = ctx.makeImage() else { return }
            let image = NSImage(cgImage: tile, size: NSSize(width: cell * 2, height: cell * 2))
            layer?.backgroundColor = NSColor(patternImage: image).cgColor
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            needsDisplay = true
        }
    }

    func makeNSView(context: Context) -> PatternView { PatternView(frame: .zero) }
    func updateNSView(_ view: PatternView, context: Context) {}
}
