import SwiftUI

/// The window with the turns of Codex's that changed a file (#206): the turns in a list, and for the one picked what was asked
/// for, over what it did to the file as the viewer draws a comparison.
struct CodexTurnsView: View {
    let model: CodexTurnsModel
    @Environment(AppStore.self) private var store
    @State private var size = CGSize(width: 1240, height: 780)

    var body: some View {
        @Bindable var model = model
        ZStack(alignment: .top) {
            VStack(spacing: 0) {
                header
                Rectangle().fill(Color.difHairline).frame(height: 1)
                if model.turns.isEmpty {
                    if model.showsLook {
                        VStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text(Self.looking(model)).font(.ui(size: 11.5)).foregroundStyle(Color.difText3).monospacedDigit()
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else {
                        EmptyListState(symbol: "text.magnifyingglass", title: L("No edits of this file in Codex's records", "Codex 的记录里没有改过这个文件"), detail: Self.missing)
                    }
                } else {
                    HStack(spacing: 0) {
                        CodexTurnList(model: model)
                            .frame(width: min(model.listWidth, max(200, size.width - 360)))
                        ResizeHandle(width: $model.listWidth, range: 200...640)
                        VStack(spacing: 0) {
                            if let turn = model.selected {
                                CodexPromptView(turn: turn, room: max(60, min(220, size.height * 0.3)))
                                Rectangle().fill(Color.difHairline).frame(height: 1)
                            }
                            ViewerPanel(project: nil)
                        }
                    }
                }
            }
            WindowOverlays()
        }
        .background(Color.difWindow)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
        .ignoresSafeArea()
    }

    private var header: some View {
        HStack(spacing: 8) {
            Text(L("Codex Edit History", "Codex 修改记录"))
                .font(.ui(size: 13, weight: .semibold))
                .foregroundStyle(Color.difText)
                .lineLimit(1)
                .fixedSize()
            HStack(spacing: 5) {
                FileIcon(path: model.path, size: 11)
                Text(model.root.lastPathComponent + "/" + model.path)
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText2)
                    .lineLimit(1)
                    .truncationMode(.head)
            }
            .padding(.horizontal, 8)
            .frame(height: UI.s(22))
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.difChip))
            .help(model.root.appendingPathComponent(model.path).path)
            Spacer(minLength: 0)
            IconButton(symbol: "arrow.clockwise", help: store.tip(L("Look Again", "重新查找"), "git.refresh"), size: 11.5, isEnabled: !model.showsLook) {
                store.lookForCodexTurns()
            }
        }
        .padding(.leading, store.isFullScreen ? 14 : 84)
        .padding(.trailing, 10)
        .frame(height: store.titlebarHeight)
        .frame(maxWidth: .infinity)
        .background(WindowDragArea())
        .background(Color.difWindow)
    }

    static func looking(_ model: CodexTurnsModel) -> String {
        guard let progress = model.progress else { return L("Reading Codex's records…", "正在读取 Codex 的记录…") }
        return L("Reading Codex's records… \(progress.done) of \(progress.total)", "正在读取 Codex 的记录… \(progress.done) / \(progress.total)")
    }

    /// What the records do not have, said wherever they are shown.
    static var missing: String {
        L("Changes Codex makes through shell commands, such as a script, aren't in its records.", "Codex 通过终端命令（比如脚本）做的修改，不在它的记录里。")
    }
}

private struct CodexTurnList: View {
    @Bindable var model: CodexTurnsModel
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(spacing: 0) {
            KeyboardList(rows: model.turns, selection: Binding(get: { model.selectedID }, set: { store.pickCodexTurn($0) }), focusToken: store.listFocusToken,
                         rowHeight: 46,
                         onKey: { event, _ in
                             guard event.keyCode == 36 || event.keyCode == 76 else { return false }
                             store.focusViewer()
                             return true
                         },
                         onDoubleClick: { _ in store.focusViewer() },
                         menu: { store.codexTurnMenu($0) }) { turn, _, _ in
                CodexTurnRow(turn: turn)
            }
            HStack(alignment: .top, spacing: 6) {
                if model.showsLook {
                    ProgressView().controlSize(.small).scaleEffect(0.6).frame(width: UI.s(12), height: UI.s(12))
                }
                Text(model.showsLook ? CodexTurnsView.looking(model) : CodexTurnsView.missing)
                    .font(.ui(size: 11)).foregroundStyle(Color.difText3).monospacedDigit()
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .overlay(alignment: .top) { Rectangle().fill(Color.difHairline).frame(height: 1) }
        }
        .background(Color.difPanel)
    }
}

private struct CodexTurnRow: View {
    let turn: CodexRecords.Turn

    private static let relative: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        formatter.locale = CodexPromptView.locale
        return formatter
    }()

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(turn.title.isEmpty ? L("No prompt on record", "没有记下提问") : turn.title)
                .font(.ui(size: 12.5))
                .foregroundStyle(turn.title.isEmpty ? Color.difText3 : Color.difText)
                .lineLimit(1)
            HStack(spacing: 6) {
                Text(Self.relative.localizedString(for: turn.date, relativeTo: Date())).lineLimit(1)
                if let word = turn.isGone ? L("deleted", "删除") : turn.isNew ? L("new file", "新建") : nil {
                    Text("·")
                    Text(word)
                }
                Spacer(minLength: 4)
                StatBadge(additions: turn.comparison.additions, deletions: turn.comparison.deletions, size: 10.5)
            }
            .font(.ui(size: 11))
            .foregroundStyle(Color.difText3)
        }
        .padding(.horizontal, 14)
        .help(CodexPromptView.date(turn))
    }
}

/// What was asked for in a turn, as it was written, and when.
private struct CodexPromptView: View {
    let turn: CodexRecords.Turn
    let room: CGFloat
    @Environment(AppStore.self) private var store

    /// That of DiffCode's language, which need not be the system's.
    static let locale = Locale(identifier: Localization.isChinese ? "zh_CN" : "en_US")

    static func date(_ turn: CodexRecords.Turn) -> String {
        turn.date.formatted(.dateTime.year().month().day().hour().minute().locale(locale))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(L("Prompt", "提问")).font(.ui(size: 11, weight: .semibold)).foregroundStyle(Color.difText2)
                Text(Self.date(turn)).font(.ui(size: 11)).foregroundStyle(Color.difText3).monospacedDigit()
                if let folder = turn.folder {
                    // Another copy of the repository: a work tree of Codex's own, say.
                    Text(L("in \((folder as NSString).abbreviatingWithTildeInPath)", "在 \((folder as NSString).abbreviatingWithTildeInPath)"))
                        .font(.ui(size: 11)).foregroundStyle(Color.difText3).lineLimit(1).truncationMode(.head)
                }
                Spacer(minLength: 0)
            }
            if turn.prompt.isEmpty {
                Text(L("Codex's record doesn't say what was asked for.", "Codex 的记录里没有这一轮的提问。")).font(.ui(size: 12)).foregroundStyle(Color.difText3)
            } else {
                CommitMessageView(fullText: turn.prompt, room: room, wholeMessage: .constant(0), shownMessage: .constant(0))
                    .id(turn.id)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.difPanel)
    }
}
