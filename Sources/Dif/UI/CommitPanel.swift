import AppKit
import SwiftUI

/// Whether a row's files go into the next commit.
enum Inclusion: Equatable { case on, mixed, off }

/// The tick in front of a row of the Changes list.
struct CommitCheckbox: View {
    var state: Inclusion
    /// The staging-area mode (#35): the tick stages and unstages.
    var staging = false
    var action: () -> Void

    var body: some View {
        let on = state != .off
        RoundedRectangle(cornerRadius: 3.5, style: .continuous)
            .fill(on ? Color.difAccent : Color.clear)
            .overlay(
                RoundedRectangle(cornerRadius: 3.5, style: .continuous)
                    .strokeBorder(on ? Color.clear : Color.difText3.opacity(0.9), lineWidth: 1.2)
            )
            .overlay {
                if state != .off {
                    Image(systemName: state == .on ? "checkmark" : "minus")
                        .font(.ui(size: 7.5, weight: .heavy))
                        .foregroundStyle(Color.difOnAccent)
                }
            }
            .frame(width: UI.s(12), height: UI.s(12))
            .frame(width: UI.s(18), height: UI.s(18))
            .contentShape(Rectangle())
            .onTapGesture(perform: action)
            .help(staging ? (on ? L("Unstage (Space)", "取消暂存 (空格)") : L("Stage (Space)", "暂存 (空格)"))
                          : (on ? L("Leave out of the commit (Space)", "不提交 (空格)") : L("Include in the commit (Space)", "提交 (空格)")))
    }
}

/// The bottom of the Changes list: what will be committed, then the message box with the Commit button in it.
/// The line above it is a divider: drag it to give the message more room or less.
struct CommitPanel: View {
    @Bindable var project: Project
    /// The height of the whole Changes column, so the box never squeezes the list out.
    var columnHeight: CGFloat
    /// The list lies across the window (#43): the box stands at its right, as tall as the list, `rowWidth` being the
    /// list's whole width.
    var across = false
    var rowWidth: CGFloat = 0
    @Environment(AppStore.self) private var store
    @State private var editing = false
    @State private var widthStart: Double?

    var body: some View {
        @Bindable var settings = store.settings
        let totals = project.commitTotals
        let staging = project.isStaging
        let partial = totals.partial
        let operation = project.status.operation
        let merging = operation == .merge
        let amend = project.amend && operation == nil
        let canCommit = (merging ? project.status.conflictCount == 0 : ((totals.files > 0 || amend) && operation == nil)) && !project.isCommitting
            && !project.commitMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        // The list keeps at least a few rows.
        let ceiling = max(Settings.commitBoxRange.lowerBound, min(Settings.commitBoxRange.upperBound, Double(columnHeight) - 220))
        let inner = VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Text(merging ? (staging ? L("Finishing the merge: what is staged", "完成合并：提交暂存区里的内容")
                                            : L("Finishing the merge: what it brought, plus the ticked files", "完成合并：合并带来的改动，加上勾选的文件"))
                                 : amend ? amendSummary(included: totals.files, partial: partial)
                                 : staging ? stagedSummary(totals.files)
                                 : L("\(totals.files) of \(project.listedFiles.count) files to commit", "将提交 \(totals.files) / \(project.listedFiles.count) 个文件")
                                   + (partial == 0 ? "" : L(" · \(partial) in part", " · \(partial) 个部分提交")))
                        .font(.ui(size: 11))
                        .foregroundStyle(Color.difText3)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    StatBadge(additions: totals.added, deletions: totals.deleted)
                }
                if amend, let remote = project.amendPushedTo.first {
                    Label(L("\(project.status.shortHead) is already on \(remote) · it can then only be pushed by force",
                            "\(project.status.shortHead) 已推送到 \(remote) · 修改后只能强制推送"), systemImage: "exclamationmark.triangle.fill")
                        .font(.ui(size: 11))
                        .foregroundStyle(Color.orange)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                VStack(spacing: 0) {
                    CommitMessageEditor(text: $project.commitMessage,
                                        placeholder: L("Commit message", "提交说明"),
                                        focusToken: store.commitFocusToken,
                                        requestedAt: store.commitFocusRequestedAt,
                                        onSubmit: { store.commitAsUsual() },
                                        onCancel: { store.focusList() },
                                        onFocusChange: { editing = $0 })
                        .padding(.horizontal, 4)
                        .padding(.top, 5)
                        .frame(maxHeight: .infinity)
                    GenerationStatus(target: .project(project.id))
                    buttonRow(canCommit: canCommit, included: totals.files, amend: amend)
                        .padding(.horizontal, 6)
                        .padding(.top, 4)
                        .padding(.bottom, 6)
                }
                .frame(height: across ? nil : min(settings.commitBoxHeight, ceiling))
                .frame(maxHeight: across ? .infinity : nil)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.difChip))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(editing ? Color.difAccent.opacity(0.7) : Color.clear, lineWidth: 1.5)
                )
                // A click on the box around the text, by the buttons, still means "write here".
                .contentShape(Rectangle())
                .onTapGesture { store.focusCommitMessage() }
            }
            .padding(.horizontal, 10)
            .padding(.top, 7)
            .padding(.bottom, 10)
        if across {
            // Beside the list: the line at its left sets its width, and it keeps the list a few hundred points.
            let most = max(CommitPanel.leastWidth, Double(rowWidth) - 300)
            HStack(spacing: 0) {
                DividerGrip(axis: .columns) { translation in
                    guard let translation else {
                        if widthStart != nil { settings.save() }
                        widthStart = nil
                        return
                    }
                    let base = widthStart ?? min(most, max(CommitPanel.leastWidth, settings.commitBoxWidth))
                    if widthStart == nil { widthStart = base }
                    settings.commitBoxWidth = min(most, max(CommitPanel.leastWidth, base - Double(translation))).rounded()
                }
                inner.frame(width: min(most, max(CommitPanel.leastWidth, settings.commitBoxWidth)))
            }
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HorizontalResizeHandle(height: $settings.commitBoxHeight, range: Settings.commitBoxRange.lowerBound...ceiling, onEnd: { settings.save() })
                inner
            }
        }
    }

    static let leastWidth: Double = 260

    /// "3 files staged": what Commit takes in the staging-area mode (#35).
    private func stagedSummary(_ count: Int) -> String {
        switch count {
        case 0 where project.narrowsChanges:
            return L("Nothing staged in this folder · tick files to stage them", "这个文件夹里没有已暂存的文件 · 勾选即可暂存")
        case 0: return L("Nothing staged · tick files to stage them", "暂存区是空的 · 勾选文件即可暂存")
        case 1: return L("1 file staged to commit", "已暂存 1 个文件，将提交")
        default: return L("\(count) files staged to commit", "已暂存 \(count) 个文件，将提交")
        }
    }

    private func amendSummary(included: Int, partial: Int) -> String {
        let head = project.status.shortHead
        if included == 0 { return L("Amending \(head): new message only", "修改 \(head)：只改提交说明") }
        if project.isStaging {
            return included == 1 ? L("Amending \(head), adding 1 staged file", "修改 \(head)，加入 1 个已暂存的文件")
                                 : L("Amending \(head), adding \(included) staged files", "修改 \(head)，加入 \(included) 个已暂存的文件")
        }
        return L("Amending \(head), adding \(included) of \(project.listedFiles.count) files", "修改 \(head)，加入 \(included) / \(project.listedFiles.count) 个文件")
            + (partial == 0 ? "" : L(" · \(partial) in part", " · \(partial) 个部分提交"))
    }

    /// Inside the box, under the text: Amend and taking back the last commit on the left, Commit on the right. In a narrow
    /// column Undo shrinks to its arrow, then the button drops its shortcut, then Amend is only its box.
    private func buttonRow(canCommit: Bool, included: Int, amend: Bool) -> some View {
        ViewThatFits(in: .horizontal) {
            buttonRow(canCommit: canCommit, included: included, amend: amend, undoNamed: true, showsKey: true, amendNamed: true)
            buttonRow(canCommit: canCommit, included: included, amend: amend, undoNamed: false, showsKey: true, amendNamed: true)
            buttonRow(canCommit: canCommit, included: included, amend: amend, undoNamed: false, showsKey: false, amendNamed: true)
            buttonRow(canCommit: canCommit, included: included, amend: amend, undoNamed: false, showsKey: false, amendNamed: false)
        }
    }

    private func buttonRow(canCommit: Bool, included: Int, amend: Bool, undoNamed: Bool, showsKey: Bool, amendNamed: Bool) -> some View {
        HStack(spacing: 8) {
            if project.status.operation == nil, !project.status.isInitial || project.amend {
                let name = L("Amend", "修改上次提交")
                let tip = L("Replace the last commit with this one: its changes plus the ticked files, with this message",
                            "用这次提交替换上一次提交：保留它的改动，加上勾选的文件，并使用这里的提交说明")
                Toggle(isOn: Binding(get: { project.amend }, set: { store.setAmend($0, in: project) })) {
                    if amendNamed { Text(name).font(.ui(size: 11.5)).foregroundStyle(Color.difText2) }
                }
                .toggleStyle(.checkbox)
                .controlSize(.small)
                .fixedSize()
                .padding(.leading, 4)
                .help(amendNamed ? tip : "\(name) · \(tip)")
                .accessibilityLabel(name)
            }
            if let last = project.lastCommit {
                let label = L("Undo \(last.shortHash)", "撤销 \(last.shortHash)")
                let tip = last.amended != nil ? L("Undo the amend; the replaced commit comes back", "撤销这次修改，被替换的提交会恢复")
                                              : L("Undo the commit just made; its changes come back to the list", "撤销刚才的提交，改动会回到列表里")
                undoButton(label: undoNamed ? label : nil).help(undoNamed ? tip : "\(label) · \(tip)")
            }
            Spacer(minLength: 4)
            if AppEnvironment.canRunAI, project.status.operation == nil {
                GenerateMessageButton(target: .project(project.id))
            }
            // Commit, or Commit and Push, whichever was picked last (#121), and joined to it a ▾ with the other (#68).
            HStack(spacing: 0) {
                Button { store.commitAsUsual() } label: {
                    HStack(spacing: 6) {
                        if project.isCommitting {
                            ProgressView().controlSize(.small).scaleEffect(0.55).frame(width: UI.s(12), height: UI.s(12))
                        }
                        Text(Self.commitTitle(merging: project.status.operation == .merge, amend: amend, thenPush: store.settings.commitThenPush))
                            .font(.ui(size: 12, weight: .semibold))
                        if showsKey { Text("⌘↩").font(.ui(size: 10, weight: .medium, design: .rounded)).opacity(0.65) }
                    }
                    .padding(.leading, 11)
                    .padding(.trailing, 9)
                    .frame(height: UI.s(24))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(commitHelp(included: included, amend: amend))
                Rectangle().fill(Color.difOnAccent.opacity(0.35)).frame(width: 1, height: UI.s(14))
                Button { commitMenu(amend: amend) } label: {
                    Image(systemName: "chevron.down")
                        .font(.ui(size: 8.5, weight: .bold))
                        .frame(width: UI.s(20), height: UI.s(24))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(L("More ways to commit", "更多提交方式"))
            }
            .foregroundStyle(Color.difOnAccent)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.difAccent.opacity(canCommit ? 1 : 0.38)))
            .fixedSize()
            .disabled(!canCommit)
        }
    }

    /// What the button is called: it always says whether a push comes after the commit (#121).
    static func commitTitle(merging: Bool, amend: Bool, thenPush: Bool) -> String {
        if merging { return thenPush ? L("Commit Merge and Push", "提交合并并推送") : L("Commit Merge", "提交合并") }
        if amend { return thenPush ? L("Amend and Push", "修改并推送") : L("Amend Commit", "修改提交") }
        return thenPush ? L("Commit and Push", "提交并推送") : L("Commit", "提交")
    }

    /// The ▾ beside the button: the way to commit that the button is not set to, which it is from then on (#121). A push
    /// has its dialog first unless Settings say to push at once (#62, #68).
    private func commitMenu(amend: Bool) {
        let menu = NSMenu()
        let thenPush = !store.settings.commitThenPush
        let title = Self.commitTitle(merging: project.status.operation == .merge, amend: amend, thenPush: thenPush)
        menu.addItem(ClosureMenuItem(thenPush && store.settings.confirmCommitPush ? title + "…" : title, key: thenPush ? "k" : "",
                                     modifiers: [.command, .option]) { [store] in store.commitFromMenu(thenPush: thenPush) })
        popUpAtPointer(menu)
    }

    private func undoButton(label: String?) -> some View {
        Button { store.undoLastCommit() } label: {
            HStack(spacing: 4) {
                Image(systemName: "arrow.uturn.backward").font(.ui(size: 9.5, weight: .semibold))
                if let label { Text(label).font(.ui(size: 11.5)).lineLimit(1) }
            }
            .foregroundStyle(Color.difText2)
            .padding(.horizontal, 6)
            .frame(height: UI.s(24))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
    }

    private func commitHelp(included: Int, amend: Bool) -> String {
        if let operation = project.status.operation {
            if operation != .merge { return L("A \(operation.command) is in progress · Continue it above the list", "正在进行 \(operation.command) · 请用列表上方的“继续”") }
            if project.status.conflictCount > 0 { return L("Resolve the conflicts first", "请先解决冲突") }
        } else if included == 0, !amend { return store.nothingToCommitHint(staging: project.isStaging) }
        if amend, !project.commitMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return store.settings.commitThenPush ? L("Replace the last commit, then push (⌘↩)", "替换上一次提交，然后推送 (⌘↩)")
                                           : L("Replace the last commit (⌘↩)", "替换上一次提交 (⌘↩)")
        }
        if project.commitMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return L("Write a commit message first", "先写提交说明") }
        if store.settings.commitThenPush {
            return project.isStaging ? L("Commit what is staged, then push (⌘↩)", "提交暂存区里的内容，然后推送 (⌘↩)")
                                     : L("Commit the ticked files, then push (⌘↩)", "提交勾选的文件，然后推送 (⌘↩)")
        }
        return project.isStaging ? L("Commit what is staged (⌘↩)", "提交暂存区里的内容 (⌘↩)")
                                 : L("Commit the ticked files (⌘↩)", "提交勾选的文件 (⌘↩)")
    }
}

/// ✨ beside Commit: the AI command writes the message for what would be committed (#35). While it runs, the button
/// shows that it does, and stops it.
struct GenerateMessageButton: View {
    var target: MessageGeneration.Target
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        let running = store.isGeneratingMessage(for: target)
        let name = store.aiName
        Button { store.generateCommitMessage() } label: {
            ZStack {
                if running && !hovering {
                    ProgressView().controlSize(.small).scaleEffect(0.55)
                } else {
                    Image(systemName: running ? "stop.fill" : "sparkles")
                        .font(.ui(size: running ? 10 : 12.5, weight: .medium))
                        .foregroundStyle(running ? Color.difText2 : Color.difAccent)
                }
            }
            .frame(width: UI.s(26), height: UI.s(24))
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(hovering ? Color.difHover : Color.clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(running ? L("Stop \(name)", "停止 \(name)")
                      : store.settings.aiTool == nil ? L("Generate the commit message with AI: set it up first", "用 AI 生成提交说明：先设置 AI")
                      : L("Generate the commit message with \(name)", "用 \(name) 生成提交说明"))
    }
}

/// While the AI writes the message for a commit box (#169): what it is doing and for how long, a way to stop it, and
/// under that the newest line a command printed.
struct GenerationStatus: View {
    var target: MessageGeneration.Target
    @Environment(AppStore.self) private var store
    @State private var hovering = false

    var body: some View {
        if let running = store.messageGenerations[target] {
            // Looked at once a second, however much the command prints.
            TimelineView(.periodic(from: running.writingSince ?? Date(), by: 1)) { context in
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 4) {
                        Text(running.status(at: context.date))
                            .monospacedDigit()
                            .foregroundStyle(Color.difText2)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Button { store.stopGeneratingMessage(for: target) } label: {
                            Text(L("Stop", "停止"))
                                .foregroundStyle(Color.difAccent)
                                .padding(.horizontal, 6)
                                .frame(height: UI.s(18))
                                .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(hovering ? Color.difHover : Color.clear))
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .fixedSize()
                        .onHover { hovering = $0 }
                        .help(L("Stop \(running.name)", "停止 \(running.name)"))
                    }
                    .font(.ui(size: 11))
                    if let line = running.progress.line {
                        Text(line)
                            .font(.ui(size: 10.5, design: .monospaced))
                            .foregroundStyle(Color.difText3)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                }
            }
            .padding(.leading, 10)
            .padding(.trailing, 6)
            .padding(.top, 3)
        }
    }
}

/// A plain multi-line text view: ⌘↩ submits, Esc goes back to the list, ⇥ moves on rather than typing a tab.
struct CommitMessageEditor: NSViewRepresentable {
    @Binding var text: String
    var placeholder: String
    var focusToken: Int
    /// When the focus was asked for: an editor that is only now being created takes it if the request is fresh.
    var requestedAt: CFTimeInterval
    var onSubmit: () -> Void
    var onCancel: () -> Void
    var onFocusChange: (Bool) -> Void
    var identifier = "commitMessage"

    final class TextView: NSTextView {
        var placeholder = "" { didSet { needsDisplay = true } }
        var onSubmit: (() -> Void)?
        var onCancel: (() -> Void)?
        var onFocusChange: ((Bool) -> Void)?

        override func keyDown(with event: NSEvent) {
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            if event.keyCode == 36 || event.keyCode == 76, flags.contains(.command) {
                onSubmit?()
                return
            }
            if event.keyCode == 53, !hasMarkedText() {
                onCancel?()
                return
            }
            super.keyDown(with: event)
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            NotificationCenter.default.removeObserver(self, name: .difSchemeChanged, object: nil)
            if window != nil {
                NotificationCenter.default.addObserver(self, selector: #selector(schemeChanged), name: .difSchemeChanged, object: nil)
            }
        }

        @objc private func schemeChanged() {
            textColor = Palette.textPrimary
            insertionPointColor = Palette.accent
            typingAttributes[.foregroundColor] = Palette.textPrimary
            needsDisplay = true
        }

        override func draw(_ dirtyRect: NSRect) {
            super.draw(dirtyRect)
            guard string.isEmpty, !hasMarkedText() else { return }
            let origin = NSPoint(x: textContainerOrigin.x + (textContainer?.lineFragmentPadding ?? 5), y: textContainerOrigin.y)
            (placeholder as NSString).draw(at: origin, withAttributes: [
                .font: font ?? NSFont.systemFont(ofSize: 12.5),
                .foregroundColor: Palette.textTertiary,
            ])
        }

        override func becomeFirstResponder() -> Bool {
            let accepted = super.becomeFirstResponder()
            if accepted { onFocusChange?(true) }
            return accepted
        }

        override func resignFirstResponder() -> Bool {
            let accepted = super.resignFirstResponder()
            if accepted {
                onFocusChange?(false)
                needsDisplay = true
            }
            return accepted
        }
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: CommitMessageEditor
        var lastToken = Int.min

        init(_ parent: CommitMessageEditor) { self.parent = parent }

        func textDidChange(_ notification: Notification) {
            guard let view = notification.object as? NSTextView else { return }
            // Letters an input method is still composing are not the message yet.
            if !view.hasMarkedText(), parent.text != view.string { parent.text = view.string }
            view.needsDisplay = true
        }

        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.insertTab(_:)):
                textView.window?.selectNextKeyView(nil)
                return true
            case #selector(NSResponder.insertBacktab(_:)):
                textView.window?.selectPreviousKeyView(nil)
                return true
            default:
                return false
            }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay

        let view = TextView()
        view.identifier = NSUserInterfaceItemIdentifier(identifier)
        view.delegate = context.coordinator
        view.drawsBackground = false
        view.isRichText = false
        view.importsGraphics = false
        view.allowsUndo = true
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticTextReplacementEnabled = false
        view.textContainerInset = NSSize(width: 2, height: 2)
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true
        view.minSize = .zero
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        scroll.documentView = view
        configure(view)
        view.string = text
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? TextView else { return }
        context.coordinator.parent = self
        // Never while an input method composes: replacing the text then threw the composition away, so pinyin typed
        // while the changes refreshed was lost.
        if !view.hasMarkedText() {
            configure(view)
            if view.string != text { view.string = text }
        }
        if context.coordinator.lastToken != focusToken {
            let first = context.coordinator.lastToken == Int.min
            context.coordinator.lastToken = focusToken
            if !first || CACurrentMediaTime() - requestedAt < 1 {
                DispatchQueue.main.async {
                    view.window?.makeFirstResponder(view)
                    view.setSelectedRange(NSRange(location: (view.string as NSString).length, length: 0))
                }
            }
        }
    }

    private func configure(_ view: TextView) {
        let font = NSFont.systemFont(ofSize: 12.5 * UI.scale)
        if view.font != font { view.font = font }
        view.textColor = Palette.textPrimary
        view.insertionPointColor = Palette.accent
        view.typingAttributes = [.font: font, .foregroundColor: Palette.textPrimary]
        view.placeholder = placeholder
        view.onSubmit = onSubmit
        view.onCancel = onCancel
        view.onFocusChange = onFocusChange
    }
}
