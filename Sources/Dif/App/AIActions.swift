import AppKit

/// The AI command writing a commit message: for which box, and the work, to stop it.
struct MessageGeneration {
    enum Target: Equatable {
        case project(UUID)
        case group(String)
    }

    var target: Target
    var task: Task<Void, Never>
}

/// An AI tool of the user's own (#35): it writes the commit message for the ticked files, and reviews a commit in a
/// terminal. DiffCode keeps no keys and calls no service; the command does whatever it does.
extension AppStore {
    /// The box the commit message goes in right now: the group's when a group's changes are in view.
    private var messageTarget: MessageGeneration.Target? {
        if let folder = groupInView { return .group(folder) }
        return currentProject.map { .project($0.id) }
    }

    /// Whether the commit box `target` is waiting for the AI command.
    func isGeneratingMessage(for target: MessageGeneration.Target) -> Bool {
        messageGeneration?.target == target
    }

    /// The name of the AI tool for the menus and the tooltips: "claude", or "AI" until one is chosen.
    var aiName: String {
        settings.aiCommand.map(AICommand.name(of:)) ?? "AI"
    }

    /// Asks the AI command for a message for what would be committed, and puts it in the box. A second press while it
    /// runs stops it.
    func generateCommitMessage() {
        guard AppEnvironment.canRunAI, let target = messageTarget else { return }
        if let running = messageGeneration {
            running.task.cancel()
            messageGeneration = nil
            if running.target == target { return }
        }
        guard let command = settings.aiCommand else {
            editAICommand { [weak self] in self?.generateCommitMessage() }
            return
        }
        let projects: [Project]
        var amend = false
        switch target {
        case .group(let folder):
            projects = groupProjects(folder).filter { !$0.includedChanges.isEmpty }
        case .project:
            guard let project = currentProject else { return }
            if let operation = project.status.operation {
                showToast(operation == .merge ? L("The merge has its message already", "合并已经有提交说明了")
                                              : L("A \(operation.command) is in progress", "正在进行 \(operation.command)"))
                return
            }
            amend = project.amend
            projects = project.includedChanges.isEmpty && !amend ? [] : [project]
        }
        guard !projects.isEmpty else {
            showToast(nothingToCommitHint(staging: settings.useStagingArea))
            return
        }
        // What was just typed is part of what gets committed, so of what the message describes.
        guard viewer.saveEdits() else { return }
        let parts = projects.map { (project: $0, parts: tickedParts(of: $0)) }
        var names: [String] = []
        if case .group(let folder) = target, projects.count > 1 { names = projects.map { groupTitle($0, in: folder) } }
        let root = projects[0].url
        let format = settings.messageFormat
        let task = Task { @MainActor [weak self] in
            do {
                var diffs: [String] = []
                for (number, item) in parts.enumerated() {
                    // In the staging-area mode (#35), what the index has is what goes in.
                    let diff = item.project.isStaging
                        ? try await WorkingTree.stagedDiff(amend: amend, in: item.project.url)
                        : try await WorkingTree.pendingDiff(whole: item.parts.whole, partial: item.parts.partial, amend: amend,
                                                            in: item.project.url)
                    if diff.isEmpty { continue }
                    diffs.append(names.isEmpty ? diff : "Repository \(names[number]):\n\n" + diff)
                }
                guard !diffs.isEmpty else {
                    throw AICommand.Failure(message: parts.contains { $0.project.isStaging }
                        ? L("What is staged has no changes to describe.", "暂存区里没有可描述的改动。")
                        : L("The ticked files have no changes to describe.", "勾选的文件里没有可描述的改动。"))
                }
                let recent = (try? await Git.runString(["log", "--no-merges", "-n", "10", "--format=%s"], in: root)) ?? ""
                let diff = diffs.joined(separator: "\n")
                var limit = AICommand.diffLimit
                if diff.utf8.count > AICommand.askAbove {
                    // A large diff (#54): all of it, or only its start, which is quicker. The box keeps waiting meanwhile.
                    guard let self, let answer = await self.askToSend(size: diff.utf8.count, command: command) else {
                        try Task.checkCancellation()
                        if let self, self.messageGeneration?.target == target { self.messageGeneration = nil }
                        return
                    }
                    try Task.checkCancellation()
                    limit = answer
                }
                let prompt = AICommand.messagePrompt(diff: diff, recent: recent.components(separatedBy: "\n"),
                                                     chinese: Localization.isChinese, limit: limit, format: format)
                let output = try await AICommand.run(command, input: Data(prompt.utf8), in: root)
                try Task.checkCancellation()
                guard let message = AICommand.message(from: output) else {
                    throw AICommand.Failure(message: L("“\(AICommand.name(of: command))” printed nothing.", "“\(AICommand.name(of: command))”没有输出任何内容。"))
                }
                self?.messageGenerated(message, for: target)
            } catch is CancellationError {
                return
            } catch {
                guard let self, self.messageGeneration?.target == target else { return }
                self.messageGeneration = nil
                self.aiFailed(error, command: command)
            }
        }
        messageGeneration = MessageGeneration(target: target, task: task)
    }

    /// Asks whether to send all of a large diff (up to `diffLimit`) or only its first `askAbove`; nil for Cancel. A run
    /// stopped while it asks takes the question away.
    private func askToSend(size: Int, command: String) async -> Int? {
        let tool = AICommand.name(of: command)
        let total = AICommand.kilobytes(size), short = AICommand.kilobytes(AICommand.askAbove), most = AICommand.kilobytes(AICommand.diffLimit)
        let whole = size <= AICommand.diffLimit
        var request = DialogRequest(style: .info, symbol: "sparkles",
                                    title: L("Send \(total) of changes to \(tool)?", "要把 \(total) 的改动交给 \(tool) 吗？"),
                                    confirmTitle: whole ? L("Send All", "全部发送") : L("Send the First \(most)", "发送前 \(most)"))
        request.message = (whole ? "" : L("At most the first \(most) is ever sent. ", "最多只会发送前 \(most)。"))
            + L("The more it reads, the longer it takes. The first \(short) is quicker, but the message may leave out what comes after it.",
                "改动越多，生成越慢。只发前 \(short) 会快一些，但提交说明可能漏掉后面的改动。")
        request.alternateTitle = L("First \(short) Only", "只发前 \(short)")
        request.tag = Self.sendDiffTag
        let answer = AnswerOnce()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                answer.continuation = continuation
                request.onConfirm = { answer.give(AICommand.diffLimit) }
                request.onAlternate = { answer.give(AICommand.askAbove) }
                request.onCancel = { answer.give(nil) }
                ask(request)
            }
        } onCancel: {
            Task { @MainActor [weak self] in
                if let self, self.dialog?.tag == Self.sendDiffTag { self.dismissPopup() }
                answer.give(nil)
            }
        }
    }

    private static let sendDiffTag = "ai.sendDiff"

    private func messageGenerated(_ message: String, for target: MessageGeneration.Target) {
        guard messageGeneration?.target == target else { return }
        messageGeneration = nil
        let previous = commitMessage(for: target)
        setCommitMessage(message, for: target)
        let name = aiName
        if previous.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || previous == message {
            showToast(L("Commit message written by \(name)", "\(name) 写好了提交说明"))
        } else {
            showToast(L("Commit message written by \(name)", "\(name) 写好了提交说明"),
                      action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
                          guard let self, self.commitMessage(for: target) == message else { return }
                          self.setCommitMessage(previous, for: target)
                      })
        }
    }

    private func commitMessage(for target: MessageGeneration.Target) -> String {
        switch target {
        case .group(let folder): return groupMessage(folder)
        case .project(let id): return project(id)?.commitMessage ?? ""
        }
    }

    private func setCommitMessage(_ text: String, for target: MessageGeneration.Target) {
        switch target {
        case .group(let folder): groupMessages[folder] = text
        case .project(let id): project(id)?.commitMessage = text
        }
    }

    /// The command failed or printed nothing useful: what it said, and a way to change it.
    private func aiFailed(_ error: Error, command: String) {
        var request = DialogRequest(style: .caution, symbol: "exclamationmark.triangle",
                                    title: L("\(AICommand.name(of: command)) could not write a commit message",
                                             "\(AICommand.name(of: command)) 没能写出提交说明"),
                                    message: error.localizedDescription,
                                    confirmTitle: L("Change Command…", "更换命令…"))
        if let failure = error as? AICommand.Failure, !failure.output.isEmpty {
            request.output = String(failure.output.suffix(4000))
        }
        request.cancelTitle = L("Close", "关闭")
        request.onConfirm = { [weak self] in self?.editAICommand() }
        ask(request)
    }

    /// Asks for the AI command, starting from the one in use. An empty line turns the AI off.
    func editAICommand(then: (() -> Void)? = nil) {
        var request = DialogRequest(
            style: .info, symbol: "sparkles",
            title: L("AI command", "AI 命令"),
            message: L("A command that reads a prompt on its input and prints the answer, such as claude -p or codex exec -. "
                       + "It runs in the repository, with your shell's PATH; DiffCode itself stores no keys and sends nothing anywhere.",
                       "一条从标准输入读取提示词、输出回答的命令，例如 claude -p 或 codex exec -。"
                       + "它在仓库目录中运行，使用你的 shell 的 PATH；DiffCode 本身不保存任何密钥，也不向任何地方发送数据。"),
            confirmTitle: then == nil ? L("Save", "保存") : L("Continue", "继续"))
        request.input = .init(placeholder: "claude -p", text: settings.aiCommand ?? "")
        request.onSubmit = { [weak self] command in
            guard let self else { return }
            self.setAICommand(command)
            if self.settings.aiCommand != nil { then?() }
        }
        ask(request)
    }

    func setAICommand(_ command: String?) {
        let line = command?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        settings.aiCommand = line.isEmpty ? nil : line
        settings.save()
    }

    /// How generated commit messages are written (#123). Choosing the user's own requirements before any are written
    /// asks for them.
    func setMessageStyle(_ style: Settings.MessageStyle) {
        if style == .custom, settings.messageRequirements.isEmpty { return editMessageRequirements() }
        settings.messageStyle = style
        settings.save()
    }

    /// Asks for the user's requirements, a few lines of text. Left empty, messages follow the recent commits again.
    func editMessageRequirements() {
        var request = DialogRequest(
            style: .info, symbol: "sparkles",
            title: L("Commit message requirements", "提交信息要求"),
            message: L("What generated messages have to follow, in your own words. Leave it empty to follow the repository's recent commits.",
                       "生成的提交信息要遵守的规则，用你自己的话写。留空则照仓库最近的提交来写。"),
            confirmTitle: L("Save", "保存"))
        request.input = .init(placeholder: L("Start with the issue number, such as ABC-123", "开头带任务号，例如 ABC-123"),
                              text: settings.messageRequirements, lines: 5)
        request.onSubmit = { [weak self] text in self?.setMessageRequirements(text) }
        ask(request)
    }

    func setMessageRequirements(_ text: String) {
        settings.messageRequirements = text.trimmingCharacters(in: .whitespacesAndNewlines)
        settings.messageStyle = settings.messageRequirements.isEmpty ? .recent : .custom
        settings.save()
    }

    // MARK: Review

    /// "Review with AI" in a commit's menu, added only where the AI can run and a terminal can show it.
    func addReviewItem(to menu: NSMenu, hash: String, shortHash: String, in project: Project) {
        guard AppEnvironment.canRunAI, AppEnvironment.hasTerminal else { return }
        menu.addItem(ClosureMenuItem(L("Review with \(aiName)", "用 \(aiName) 审查")) { [weak self, weak project] in
            guard let self, let project else { return }
            self.reviewCommit(hash, shortHash: shortHash, in: project)
        })
    }

    func reviewLastCommit() {
        guard let project = currentProject else { return }
        Task { @MainActor [weak self] in
            guard let self else { return }
            guard let head = try? await Git.head(in: project.url) else {
                self.showToast(L("There are no commits yet", "还没有提交"))
                return
            }
            self.reviewCommit(head, shortHash: String(head.prefix(7)), in: project)
        }
    }

    /// Opens a terminal in which the AI command reviews the commit `hash`: the commit goes to it, with what to look
    /// for, on its input, and the shell stays when it is done, for asking more.
    func reviewCommit(_ hash: String, shortHash: String, in project: Project) {
        guard AppEnvironment.canRunAI, AppEnvironment.hasTerminal else { return }
        guard let command = settings.aiCommand else {
            editAICommand { [weak self, weak project] in
                guard let self, let project else { return }
                self.reviewCommit(hash, shortHash: shortHash, in: project)
            }
            return
        }
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                // A merge as the changes it brought to its first parent; `-m` for gits older than 2.31.
                let commit = try await Git.runString(["show", "-m", "--first-parent", "--no-ext-diff", "--stat", "--patch",
                                                      "-M", "--format=fuller", hash], in: project.url)
                let file: URL
                if project.isRemote {
                    // The command runs on this Mac (#13): the prompt goes in a file here.
                    file = DiffLoader.scratchDirectory.appendingPathComponent(AICommand.reviewFile)
                } else {
                    let gitPath = try await Git.runString(["rev-parse", "--git-path", AICommand.reviewFile], in: project.url)
                        .trimmingCharacters(in: .newlines)
                    file = gitPath.hasPrefix("/") ? URL(fileURLWithPath: gitPath) : project.url.appendingPathComponent(gitPath)
                }
                let prompt = AICommand.reviewPrompt(commit: commit, chinese: Localization.isChinese)
                try Data(prompt.utf8).write(to: file)
                let start = TerminalStart(
                    line: AICommand.reviewLine(command, file: file.path, then: Shell.launch(self.settings.terminalShell).execWords),
                    banner: L("Reviewing \(shortHash) with \(AICommand.name(of: command))…", "正在用 \(AICommand.name(of: command)) 审查 \(shortHash)…"))
                _ = self.terminals.open(in: project, start: start)
            } catch {
                self.showToast(L("Could not prepare the review: \(error.localizedDescription)", "没能准备审查：\(error.localizedDescription)"))
            }
        }
    }
}

/// Hands the answer to a question on to whoever waits for it, once: the dialog's buttons and a stopped run may both try.
@MainActor private final class AnswerOnce: @unchecked Sendable {
    var continuation: CheckedContinuation<Int?, Never>?

    func give(_ answer: Int?) {
        continuation?.resume(returning: answer)
        continuation = nil
    }
}
