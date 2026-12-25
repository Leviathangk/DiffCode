import SwiftUI

/// A question or notice in DiffCode's own style: what it is about, the files it touches, and two clear buttons.
/// ↩ answers yes, Esc (or a click outside) no.
struct DialogView: View {
    let request: DialogRequest
    @Environment(AppStore.self) private var store
    @State private var focus = ListFocus()
    @State private var text = ""
    @State private var secondText = ""
    /// The lines after the second (#116).
    @State private var moreTexts: [String] = []
    /// The second line was typed in or picked: it no longer follows the first.
    @State private var secondEdited = false
    @FocusState private var focusedField: Field?
    @State private var editingLines = false

    private enum Field: Hashable { case first, second, more(Int) }

    private var tint: Color {
        switch request.style {
        case .destructive: return Color.difRemoved
        case .caution: return Color.difWarning
        case .info: return Color.difAccent
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // A title alone sits level with the icon; with a message under it, the two start together.
            HStack(alignment: request.message.isEmpty ? .center : .top, spacing: 14) {
                Image(systemName: request.symbol)
                    .font(.ui(size: 17, weight: .semibold))
                    .foregroundStyle(tint)
                    .frame(width: UI.s(38), height: UI.s(38))
                    .background(Circle().fill(tint.opacity(0.15)))
                VStack(alignment: .leading, spacing: 6) {
                    Text(request.title)
                        .font(.ui(size: 15, weight: .semibold))
                        .foregroundStyle(Color.difText)
                        .fixedSize(horizontal: false, vertical: true)
                    if !request.message.isEmpty {
                        Text(request.message)
                            .font(.ui(size: 12.5))
                            .foregroundStyle(Color.difText2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 20)
            .padding(.top, 20)

            if let target = request.target {
                TargetRow(target: target) { store.changeDialogTarget() }
                    .padding(.horizontal, 20)
                    .padding(.top, 14)
            }

            if !request.items.isEmpty {
                // Lazy: a push of 300 files listed them all, and a plain stack laid every row out again at each turn of
                // the wheel (about 60 ms each), so scrolling stuttered.
                let list = LazyVStack(spacing: 0) {
                    ForEach(Array(request.items.enumerated()), id: \.offset) { index, item in
                        if index > 0 {
                            Rectangle().fill(Color.difHairline).frame(height: 1).padding(.leading, item.isHeader ? 0 : 36)
                        }
                        ItemRow(item: item) { action in store.answerDialogItemAction(item: index, action: action) }
                    }
                    if request.hiddenCount > 0 {
                        Rectangle().fill(Color.difHairline).frame(height: 1)
                        Text(L("…and \(request.hiddenCount) more", "…以及另外 \(request.hiddenCount) 个"))
                            .font(.ui(size: 11.5))
                            .foregroundStyle(Color.difText3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12)
                            .frame(height: UI.s(28))
                    }
                }
                Group {
                    // A long list (the remotes of many repositories) scrolls rather than pushing the buttons away.
                    if request.items.count > Self.unscrolledItems {
                        ScrollView { list }.frame(height: UI.s(31) * (CGFloat(Self.unscrolledItems) + 0.5))
                    } else {
                        list
                    }
                }
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.difChip))
                .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                .padding(.horizontal, 20)
                .padding(.top, 16)
            }

            if !request.choices.isEmpty {
                VStack(spacing: 0) {
                    ForEach(Array(request.choices.enumerated()), id: \.offset) { index, choice in
                        if index > 0 { Rectangle().fill(Color.difHairline).frame(height: 1).padding(.leading, 36) }
                        ChoiceRow(choice: choice, picked: index == request.choice) { store.pickDialogChoice(index) }
                    }
                }
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.difChip))
                .padding(.horizontal, 20)
                .padding(.top, 14)
            }

            if let input = request.input {
                field(input, text: $text, as: .first)
                    .padding(.horizontal, 20)
                    .padding(.top, 14)
                    .onAppear {
                        text = input.text
                        // A field of several lines takes the keyboard itself.
                        guard input.lines == 1 else { return }
                        // After the dialog's own key catcher has taken the keyboard.
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
                            focusedField = .first
                            if let range = input.selection {
                                // Once the field editor has the text: part of it picked, as a rename picks the name.
                                DispatchQueue.main.async {
                                    (NSApp.keyWindow?.firstResponder as? NSTextView)?.setSelectedRange(range)
                                }
                            }
                        }
                    }
            }

            if let input = request.secondInput {
                field(input, text: $secondText, as: .second)
                    .padding(.horizontal, 20)
                    .padding(.top, 4)
                    .onAppear { secondText = input.text }
                    .onChange(of: text) { _, first in
                        if let follows = input.follows, !secondEdited { secondText = follows(first.trimmingCharacters(in: .whitespaces)) }
                    }
                    .onChange(of: secondText) { _, second in
                        if let follows = input.follows, second != follows(text.trimmingCharacters(in: .whitespaces)) { secondEdited = true }
                    }
            }

            ForEach(Array(request.moreInputs.enumerated()), id: \.offset) { index, input in
                field(input, text: Binding(get: { moreTexts.indices.contains(index) ? moreTexts[index] : input.text },
                                           set: { value in
                                               if moreTexts.count != request.moreInputs.count { moreTexts = request.moreInputs.map(\.text) }
                                               moreTexts[index] = value
                                           }), as: .more(index))
                    .padding(.horizontal, 20)
                    .padding(.top, 4)
            }

            if let option = request.option {
                Toggle(isOn: Binding(get: { option.isOn }, set: { _ in store.toggleDialogOption() })) {
                    Text(option.title)
                        .font(.ui(size: 12.5))
                        .foregroundStyle(Color.difText)
                }
                .toggleStyle(.checkbox)
                .padding(.horizontal, 20)
                .padding(.top, request.input == nil ? 14 : 2)
            }

            if let output = request.output, !output.isEmpty {
                ScrollView {
                    Text(output)
                        .font(.code(11.5))
                        .foregroundStyle(Color.difText2)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
                .frame(maxHeight: 180)
                .fixedSize(horizontal: false, vertical: true)
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.difChip))
                .padding(.horizontal, 20)
                .padding(.top, 14)
            }

            HStack(spacing: 10) {
                Spacer()
                if let cancel = request.cancelTitle {
                    DialogButton(title: cancel, keys: "Esc", style: .plain) { store.answerDialog(confirmed: false) }
                }
                if let alternate = request.alternateTitle {
                    DialogButton(title: alternate, keys: "", style: .plain) { store.answerDialogAlternate() }
                }
                let blocked = (request.input.map { $0.problem(text.trimmingCharacters(in: .whitespaces)) != nil } ?? false)
                    || (request.secondInput.map { $0.problem(secondText.trimmingCharacters(in: .whitespaces)) != nil } ?? false)
                    || request.moreInputs.indices.contains { request.moreInputs[$0].problem(answeredMore[$0].trimmingCharacters(in: .whitespaces)) != nil }
                let destructive = request.style == .destructive
                    || (request.choices.indices.contains(request.choice) && request.choices[request.choice].destructive)
                DialogButton(title: request.confirmTitle, keys: (request.input?.lines ?? 1) > 1 ? "⌘↩" : "↩", style: destructive ? .destructive : .primary) {
                    store.answerDialog(confirmed: true, text: text, secondText: secondText, moreTexts: answeredMore)
                }
                .disabled(blocked)
                .opacity(blocked ? 0.45 : 1)
            }
            .padding(.horizontal, 20)
            .padding(.top, 20)
            .padding(.bottom, 18)
        }
        .background(
            KeyCatcher(focus: focus, focusToken: store.dialogFocusToken, name: "dialog", onKey: { event in
                switch event.keyCode {
                case 36, 76:
                    store.answerDialog(confirmed: true, text: text, secondText: secondText, moreTexts: answeredMore)
                    return true
                case 125, 126:
                    guard !request.choices.isEmpty else { return false }
                    store.pickDialogChoice(request.choice + (event.keyCode == 125 ? 1 : -1))
                    return true
                default:
                    return false
                }
            }, onFocusChange: { _ in })
        )
    }
}

extension DialogView {
    /// Items past this many scroll.
    static let unscrolledItems = 10

    /// The lines after the second as typed, or as given while untouched.
    private var answeredMore: [String] {
        moreTexts.count == request.moreInputs.count ? moreTexts : request.moreInputs.map(\.text)
    }

    /// A line to type, with its label over it when the dialog has two, and why it cannot be used yet under it.
    @ViewBuilder
    private func field(_ input: DialogRequest.Input, text: Binding<String>, as which: Field) -> some View {
        let trimmed = text.wrappedValue.trimmingCharacters(in: .whitespaces)
        let problem = trimmed.isEmpty ? nil : input.problem(trimmed)
        VStack(alignment: .leading, spacing: 5) {
            if let label = input.label {
                Text(label)
                    .font(.ui(size: 11.5, weight: .medium))
                    .foregroundStyle(Color.difText2)
            }
            if input.lines > 1 {
                linesField(input, text: text)
            } else {
                HStack(spacing: 8) {
                    Group {
                        if input.isSecret { SecureField(input.placeholder, text: text) } else { TextField(input.placeholder, text: text) }
                    }
                        .textFieldStyle(.plain)
                        .font(.ui(size: 13))
                        .padding(.horizontal, 10)
                        .frame(height: UI.s(30))
                        .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.difChip))
                        .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .strokeBorder(problem != nil ? Color.difRemoved.opacity(0.8) : Color.difAccent.opacity(focusedField == which ? 0.7 : 0),
                                          lineWidth: 1.5))
                        .focused($focusedField, equals: which)
                        .onSubmit { submit(from: which) }
                        .onExitCommand { store.answerDialog(confirmed: false) }
                    if let message = input.pickParent {
                        DialogButton(title: L("Choose…", "选择…"), keys: "", style: .plain) { pickParent(message, text: text) }
                    }
                    if let message = input.pickFile {
                        DialogButton(title: L("Choose…", "选择…"), keys: "", style: .plain) { pickFile(message, text: text, as: which) }
                    }
                }
            }
            Text(problem ?? " ")
                .font(.ui(size: 11))
                .foregroundStyle(Color.difRemoved)
                .lineLimit(1)
        }
    }

    /// A field of several lines, the editor the commit message is typed in: ↩ starts a line, ⌘↩ answers, Esc cancels.
    private func linesField(_ input: DialogRequest.Input, text: Binding<String>) -> some View {
        CommitMessageEditor(text: text, placeholder: input.placeholder, focusToken: 1, requestedAt: CACurrentMediaTime(),
                            onSubmit: { submit(from: .first) }, onCancel: { store.answerDialog(confirmed: false) },
                            onFocusChange: { editingLines = $0 }, identifier: "dialogLines")
            .padding(.horizontal, 5)
            .padding(.vertical, 5)
            .frame(height: UI.s(12 + 17 * CGFloat(input.lines)))
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Color.difChip))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous)
                .strokeBorder(Color.difAccent.opacity(editingLines ? 0.7 : 0), lineWidth: 1.5))
    }

    /// The folder a path's last part goes in, picked in a panel: the path becomes that folder and the same last part.
    private func pickParent(_ message: String, text: Binding<String>) {
        let current = URL(fileURLWithPath: (text.wrappedValue as NSString).expandingTildeInPath)
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.message = message
        panel.prompt = L("Choose", "选择")
        if !text.wrappedValue.isEmpty { panel.directoryURL = current.deletingLastPathComponent() }
        guard panel.runModal() == .OK, let folder = panel.url else { return }
        let leaf = text.wrappedValue.isEmpty ? "" : current.lastPathComponent
        text.wrappedValue = leaf.isEmpty ? folder.path : folder.appendingPathComponent(leaf).path
        secondEdited = true
    }

    /// A file, or both fields' at once. Opens where the field's file is, or the other's.
    private func pickFile(_ message: String, text: Binding<String>, as which: Field) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.message = message
        panel.prompt = L("Choose", "选择")
        let near = [text.wrappedValue, which == .first ? secondText : self.text].lazy.compactMap(ComparedFiles.parse).first { $0.isFileURL }
        if let folder = near?.deletingLastPathComponent() ?? store.folderOnThisMac { panel.directoryURL = folder }
        guard panel.runModal() == .OK else { return }
        let picked = panel.urls.map(ComparedFiles.label)
        switch picked.count {
        case 0: break
        case 1:
            text.wrappedValue = picked[0]
            // On to the side still to be named.
            if which == .first, secondText.isEmpty { focusedField = .second }
        default: (self.text, secondText) = (picked[0], picked[1])
        }
    }

    /// Return in a field: on to the second line while that cannot be used yet, otherwise the answer.
    private func submit(from which: Field) {
        if which == .first, let second = request.secondInput, second.problem(secondText.trimmingCharacters(in: .whitespaces)) != nil {
            focusedField = .second
            return
        }
        store.answerDialog(confirmed: true, text: text, secondText: secondText, moreTexts: answeredMore)
    }
}

/// One of the dialog's choices: a radio button, its name, and what it does.
private struct ChoiceRow: View {
    var choice: DialogRequest.Choice
    var picked: Bool
    var pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(alignment: .top, spacing: 10) {
                Circle()
                    .strokeBorder(picked ? Color.difAccent : Color.difText3, lineWidth: picked ? UI.s(4.5) : 1.2)
                    .frame(width: UI.s(14), height: UI.s(14))
                    .padding(.top, UI.s(1.5))
                VStack(alignment: .leading, spacing: 2) {
                    Text(choice.title)
                        .font(.ui(size: 12.5, weight: .semibold))
                        .foregroundStyle(Color.difText)
                    if !choice.detail.isEmpty {
                        Text(choice.detail)
                            .font(.ui(size: 11.5))
                            .foregroundStyle(Color.difText2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

private struct ItemRow: View {
    var item: DialogRequest.Item
    var perform: (Int) -> Void = { _ in }

    var body: some View {
        HStack(spacing: 8) {
            if item.isHeader {
                EmptyView()
            } else if let path = item.path {
                FileIcon(path: path, size: 12)
            } else {
                Image(systemName: item.symbol ?? "doc")
                    .font(.ui(size: 11.5))
                    .foregroundStyle(Color.difText2)
                    .frame(width: UI.s(17), height: UI.s(16))
            }
            Text(item.title)
                .font(.ui(size: 12.5, weight: item.isHeader ? .semibold : .medium))
                .foregroundStyle(item.kind.map { Color.status($0) } ?? Color.difText)
                .lineLimit(1)
                .layoutPriority(1)
            Text(item.detail)
                .font(.ui(size: 11.5))
                .foregroundStyle(Color.difText3)
                .lineLimit(1)
                .truncationMode(item.truncatesMiddle ? .middle : .head)
            Spacer(minLength: 4)
            if let lines = item.lines {
                HStack(spacing: 4) {
                    if lines.added > 0 { Text("+\(lines.added)").foregroundStyle(Color.difAdded) }
                    if lines.removed > 0 { Text("−\(lines.removed)").foregroundStyle(Color.difRemoved) }
                }
                .font(.ui(size: 11, weight: .medium, design: .rounded))
                .fixedSize()
            }
            if let kind = item.kind {
                Text(kind.letter)
                    .font(.ui(size: 10.5, weight: .bold, design: .rounded))
                    .foregroundStyle(Color.status(kind))
            }
            ForEach(Array(item.actions.enumerated()), id: \.offset) { index, action in
                ItemActionButton(action: action) { perform(index) }
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, item.actions.isEmpty ? 12 : 6)
        .frame(height: UI.s(30))
        .background(item.isHeader ? Color.difText.opacity(0.04) : Color.clear)
        .help(item.path ?? item.detail)
    }
}

/// A small button at the end of an item (edit, remove), lit while the pointer is on it.
private struct ItemActionButton: View {
    var action: DialogRequest.ItemAction
    var perform: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: perform) {
            Image(systemName: action.symbol)
                .font(.ui(size: 11.5, weight: .medium))
                .foregroundStyle(hovering && action.destructive ? Color.difRemoved : hovering ? Color.difText : Color.difText2)
                .frame(width: UI.s(24), height: UI.s(22))
                .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(Color.difText.opacity(hovering ? 0.1 : 0)))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!action.isEnabled)
        .opacity(action.isEnabled ? 1 : 0.35)
        .onHover { hovering = $0 && action.isEnabled }
        .help(action.help)
    }
}

struct DialogButton: View {
    enum Style { case plain, primary, destructive }

    var title: String
    var keys: String
    var style: Style
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                Text(title).font(.ui(size: 12.5, weight: .semibold))
                Text(keys)
                    .font(.ui(size: 10.5, weight: .medium, design: .rounded))
                    .opacity(0.6)
            }
            .foregroundStyle(style == .plain ? Color.difText : style == .primary ? Color.difOnAccent : Color.white)
            .padding(.horizontal, 14)
            .frame(minWidth: UI.s(84))
            .frame(height: UI.s(30))
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(fill))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }

    private var fill: Color {
        switch style {
        case .plain: return hovering ? Color.difText.opacity(0.14) : Color.difChip
        case .primary: return Color.difAccent.opacity(hovering ? 0.85 : 1)
        case .destructive: return Color(NSColor(hex: 0xD9453C)).opacity(hovering ? 0.85 : 1)
        }
    }
}

/// Where a push goes or a pull comes from, and the button that changes it (#143).
private struct TargetRow: View {
    var target: DialogRequest.Target
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 8) {
            Text(target.label).font(.ui(size: 12.5)).foregroundStyle(Color.difText2)
            Button(action: action) {
                HStack(spacing: 7) {
                    Image(systemName: "cloud").font(.ui(size: 11)).foregroundStyle(Color.difText2)
                    Text(target.title).font(.ui(size: 12.5, weight: .medium)).foregroundStyle(Color.difText).lineLimit(1).truncationMode(.middle)
                    Image(systemName: "chevron.down").font(.ui(size: 9, weight: .semibold)).foregroundStyle(Color.difText3)
                }
                .padding(.horizontal, 10)
                .frame(height: UI.s(26))
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(hovering ? Color.difSelection : Color.difChip))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
            .help(L("Pick another branch", "选择其他分支"))
            Spacer(minLength: 0)
        }
    }
}
