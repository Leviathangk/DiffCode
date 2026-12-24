import AppKit

/// The AI writing a commit message for one box: the work, to stop it.
struct MessageGeneration {
    /// A commit box: a project's, or a group's by its folder.
    enum Target: Hashable {
        case project(UUID)
        case group(String)
    }

    /// Tells this run from one stopped before it in the same box.
    var id: UUID
    var task: Task<Void, Never>
    /// What writes: "claude", or a service's model.
    var name: String
    /// When it was given the changes; nil while they are read, and while the user is asked how much of them it gets.
    var writingSince: Date?
    /// What a command prints meanwhile (#169).
    var progress: AICommand.Progress

    /// What the commit box says of it (#169): "claude is writing · 23 s".
    func status(at date: Date) -> String {
        guard let writingSince else { return L("Reading the changes…", "正在读取改动…") }
        let time = Self.duration(Int(max(0, date.timeIntervalSince(writingSince))))
        return L("\(name) is writing · \(time)", "\(name) 正在写 · \(time)")
    }

    /// "23 s", "1 min 5 s".
    static func duration(_ all: Int) -> String {
        let minutes = all / 60, seconds = all % 60
        return minutes == 0 ? L("\(seconds) s", "\(seconds) 秒") : L("\(minutes) min \(seconds) s", "\(minutes) 分 \(seconds) 秒")
    }
}

/// AI for commits (#35, #123), only ever at the user's click. A command of the user's own writes the commit message for
/// the ticked files, and reviews a commit in a terminal; what it talks to is its own business. Or a service with an
/// OpenAI-compatible API, which the user gave an address, a model and a key, writes the message.
extension AppStore {
    /// The box the commit message goes in right now: the group's when a group's changes are in view.
    private var messageTarget: MessageGeneration.Target? {
        if let folder = groupInView { return .group(folder) }
        return currentProject.map { .project($0.id) }
    }

    /// Whether the commit box `target` is waiting for the AI.
    func isGeneratingMessage(for target: MessageGeneration.Target) -> Bool {
        messageGenerations[target] != nil
    }

    /// Stops the AI writing for the box `target`; false when it was not.
    @discardableResult
    func stopGeneratingMessage(for target: MessageGeneration.Target) -> Bool {
        guard let running = messageGenerations.removeValue(forKey: target) else { return false }
        running.task.cancel()
        return true
    }

    /// Takes the run `id` off the list as it ends; false for one that was stopped, whose answer nobody waits for.
    private func endGeneration(_ id: UUID, for target: MessageGeneration.Target) -> Bool {
        guard messageGenerations[target]?.id == id else { return false }
        messageGenerations[target] = nil
        return true
    }

    /// Whose commit box it is, to say so; nil for the one on screen, which needs no telling.
    private func owner(of target: MessageGeneration.Target) -> String? {
        guard target != messageTarget else { return nil }
        switch target {
        case .group(let folder): return groupName(folder)
        case .project(let id): return project(id)?.name
        }
    }

    /// The name of what writes commit messages, for the tooltips: "claude", a service's model, or "AI" until one is
    /// chosen.
    var aiName: String { settings.aiTool?.name ?? "AI" }

    /// Asks the AI for a message for what would be committed, and puts it in the box. A second press while it
    /// runs stops it. What it is writing for other projects goes on (#161).
    func generateCommitMessage() {
        guard AppEnvironment.canRunAI, let target = messageTarget else { return }
        if stopGeneratingMessage(for: target) { return }
        guard let tool = settings.aiTool else { return askForAI() }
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
        let keys = aiKeys, hasKey = settings.aiHasKey
        let id = UUID(), progress = AICommand.Progress()
        let task = Task { @MainActor [weak self] in
            do {
                var diffs: [String] = []
                for (number, item) in parts.enumerated() {
                    // In the staging-area mode (#35), what the index has is what goes in, or what it has of the folder the
                    // project is narrowed to.
                    let diff = item.project.isStaging
                        ? try await WorkingTree.stagedDiff(only: item.project.stagedAlone, amend: amend, in: item.project.url)
                        : try await WorkingTree.pendingDiff(whole: item.parts.whole, partial: item.parts.partial, amend: amend,
                                                            in: item.project.url)
                    if diff.isEmpty { continue }
                    // Keys and passwords stay here (#149).
                    let shown = await Task.detached { Withheld.fromDiff(diff) }.value
                    diffs.append(names.isEmpty ? shown : "Repository \(names[number]):\n\n" + shown)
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
                    guard let self, let answer = try await self.askToSend(size: diff.utf8.count, to: tool.name, for: target, run: id) else {
                        _ = self?.endGeneration(id, for: target)
                        return
                    }
                    try Task.checkCancellation()
                    limit = answer
                }
                let prompt = AICommand.messagePrompt(diff: diff, recent: recent.components(separatedBy: "\n"),
                                                     chinese: Localization.isChinese, limit: limit, format: format)
                if self?.messageGenerations[target]?.id == id { self?.messageGenerations[target]?.writingSince = Date() }
                let output: String
                switch tool {
                case .command(let command): output = try await AICommand.run(command, input: Data(prompt.utf8), in: root, progress: progress)
                case .endpoint(let endpoint):
                    // The key is fetched from its store only now, for this one request, and only when there is one.
                    let key = hasKey ? try await Self.savedKey(of: endpoint, in: keys) : nil
                    try Task.checkCancellation()
                    output = try await endpoint.ask(prompt, key: key)
                }
                try Task.checkCancellation()
                guard let message = AICommand.message(from: output) else {
                    throw AICommand.Failure(message: L("“\(tool.name)” printed nothing.", "“\(tool.name)”没有输出任何内容。"))
                }
                guard let self, self.endGeneration(id, for: target) else { return }
                self.messageGenerated(message, by: tool.name, for: target)
            } catch is CancellationError {
                return
            } catch {
                // It is on the list until it has told: stopped before that, there is nothing to tell.
                guard let self, (try? await self.untilNothingIsAsked()) != nil, self.endGeneration(id, for: target) else { return }
                self.aiFailed(error, tool: tool, for: target)
            }
        }
        messageGenerations[target] = MessageGeneration(id: id, task: task, name: tool.name, progress: progress)
    }

    /// Waits until a question of the AI's may come up. Nobody clicked for it just now: it must not take away one that is
    /// being answered, another project's among them, nor a popup the user opened (#161). The Git graph stays open under it.
    private func untilNothingIsAsked() async throws {
        while let popup, popup != .gitGraph { try await Task.sleep(nanoseconds: 100_000_000) }
    }

    /// Asks whether to send all of a large diff (up to `diffLimit`) or only its first `askAbove`; nil for Cancel. A run
    /// stopped while it asks takes the question away.
    private func askToSend(size: Int, to tool: String, for target: MessageGeneration.Target, run: UUID) async throws -> Int? {
        try await untilNothingIsAsked()
        let total = AICommand.kilobytes(size), short = AICommand.kilobytes(AICommand.askAbove), most = AICommand.kilobytes(AICommand.diffLimit)
        let whole = size <= AICommand.diffLimit
        let title = owner(of: target).map { L("Send \(total) of changes in \($0) to \(tool)?", "要把 \($0) 里 \(total) 的改动交给 \(tool) 吗？") }
            ?? L("Send \(total) of changes to \(tool)?", "要把 \(total) 的改动交给 \(tool) 吗？")
        var request = DialogRequest(style: .info, symbol: "sparkles", title: title,
                                    confirmTitle: whole ? L("Send All", "全部发送") : L("Send the First \(most)", "发送前 \(most)"))
        request.message = (whole ? "" : L("At most the first \(most) is ever sent. ", "最多只会发送前 \(most)。"))
            + L("The more it reads, the longer it takes. The first \(short) is quicker, but the message may leave out what comes after it.",
                "改动越多，生成越慢。只发前 \(short) 会快一些，但提交说明可能漏掉后面的改动。")
        request.alternateTitle = L("First \(short) Only", "只发前 \(short)")
        let tag = "ai.sendDiff.\(run)"
        request.tag = tag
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
                if let self, self.dialog?.tag == tag { self.dismissPopup() }
                answer.give(nil)
            }
        }
    }

    private func messageGenerated(_ message: String, by name: String, for target: MessageGeneration.Target) {
        let previous = commitMessage(for: target)
        setCommitMessage(message, for: target)
        let text = owner(of: target).map { L("Commit message for \($0) written by \(name)", "\(name) 写好了 \($0) 的提交说明") }
            ?? L("Commit message written by \(name)", "\(name) 写好了提交说明")
        if previous.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || previous == message {
            showToast(text)
        } else {
            showToast(text, action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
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

    /// The key saved for `endpoint`. The Keychain may stop to ask the user, so not on the main thread.
    private nonisolated static func savedKey(of endpoint: AIEndpoint, in keys: any AIKeyStore) async throws -> APIKey {
        guard let account = endpoint.account else { throw AICommand.Failure(message: L("This is not a web address", "这不是一个网址")) }
        let key: APIKey?
        do { key = try await Task.detached { try keys.read(account) }.value } catch {
            throw AICommand.Failure(message: L("The saved key could not be read.", "没能读取保存的密钥。"), output: error.localizedDescription)
        }
        guard let key else {
            throw AICommand.Failure(message: L("The saved key is gone. Enter it again in the API settings.", "保存的密钥不见了。请在接口设置里重新填写。"))
        }
        return key
    }

    /// The AI failed or answered nothing useful: what it said, and a way to change it.
    private func aiFailed(_ error: Error, tool: AITool, for target: MessageGeneration.Target) {
        var isEndpoint = false
        if case .endpoint = tool { isEndpoint = true }
        let title = owner(of: target).map { L("\(tool.name) could not write a commit message for \($0)", "\(tool.name) 没能写出 \($0) 的提交说明") }
            ?? L("\(tool.name) could not write a commit message", "\(tool.name) 没能写出提交说明")
        var request = DialogRequest(style: .caution, symbol: "exclamationmark.triangle", title: title,
                                    message: error.localizedDescription,
                                    confirmTitle: isEndpoint ? L("API Settings…", "接口设置…") : L("Change Command…", "更换命令…"))
        if let failure = error as? AICommand.Failure, !failure.output.isEmpty {
            request.output = String(failure.output.suffix(4000))
        }
        request.cancelTitle = L("Close", "关闭")
        request.onConfirm = { [weak self] in isEndpoint ? self?.editAIEndpoint() : self?.editAICommand() }
        ask(request)
    }

    /// The first ✨: asks for a command, with a service's API as the other way, and then writes the message.
    private func askForAI() {
        let generate = { [weak self] in self?.generateCommitMessage() }
        var request = aiCommandRequest(then: { generate() })
        request.alternateTitle = L("Use an API…", "改用 API…")
        request.onAlternate = { [weak self] in self?.editAIEndpoint(then: { generate() }) }
        ask(request)
    }

    /// Asks for the AI command, starting from the one in use. An empty line turns the AI off.
    func editAICommand(then: (() -> Void)? = nil) {
        ask(aiCommandRequest(then: then))
    }

    private func aiCommandRequest(then: (() -> Void)?) -> DialogRequest {
        var request = DialogRequest(
            style: .info, symbol: "sparkles",
            title: L("AI command", "AI 命令"),
            message: L("A command that reads a prompt on its input and prints the answer, such as claude -p or codex exec -. "
                       + "It runs in the repository, with your shell's PATH, only when you ask; it uses its own sign-in, and what it sends is up to it.",
                       "一条从标准输入读取提示词、输出回答的命令，例如 claude -p 或 codex exec -。"
                       + "它在仓库目录中运行，使用你的 shell 的 PATH，只在你点的时候运行；登录和发送到哪里由命令自己决定。"),
            confirmTitle: then == nil ? L("Save", "保存") : L("Continue", "继续"))
        request.input = .init(placeholder: "claude -p", text: settings.aiCommand ?? "")
        request.onSubmit = { [weak self] command in
            guard let self else { return }
            self.setAICommand(command)
            if self.settings.aiCommand != nil { then?() }
        }
        return request
    }

    func setAICommand(_ command: String?) {
        let line = command?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        settings.aiCommand = line.isEmpty ? nil : line
        settings.aiUsesEndpoint = false
        settings.save()
    }

    /// Back to the service set up before.
    func useAIEndpoint() {
        settings.aiUsesEndpoint = settings.aiEndpoint != nil
        settings.save()
    }

    /// Asks for a service with an OpenAI-compatible API (#123): its address, the model, and the key when it needs one.
    /// A key saved before is not shown; left empty, it stays. An empty address removes the service and its key.
    func editAIEndpoint(then: (() -> Void)? = nil) {
        var request = DialogRequest(
            style: .info, symbol: "sparkles",
            title: L("AI service", "AI 接口"),
            message: L("A service with an OpenAI-compatible API, such as DeepSeek, Kimi, Qwen, OpenRouter, or Ollama on this Mac. "
                       + "Each time you click ✨, the changes to be committed are sent there, and nothing at any other time.",
                       "兼容 OpenAI 接口的服务，例如 DeepSeek、Kimi、通义千问、OpenRouter，或本机的 Ollama。"
                       + "每次点 ✨ 时，把要提交的改动发给它；其他时候不发送任何内容。"),
            confirmTitle: then == nil ? L("Save", "保存") : L("Continue", "继续"))
        let current = settings.aiEndpoint
        request.input = .init(placeholder: "https://api.deepseek.com", text: current?.address ?? "", label: L("Address", "地址"), problem: { text in
            guard !text.isEmpty else { return nil }
            do { _ = try AIEndpoint.Address(text); return nil } catch { return error.localizedDescription }
        })
        request.secondInput = .init(placeholder: "deepseek-flash", text: current?.model ?? "", label: L("Model", "模型"),
                                    problem: { $0.isEmpty ? L("Enter the model's name", "填写模型名") : nil })
        let saved = settings.aiHasKey ? current?.host : nil
        request.moreInputs = [.init(placeholder: saved.map { L("Saved for \($0); leave empty to keep it", "已为 \($0) 保存，留空则不变") }
                                        ?? L("Leave empty if the service needs none, as Ollama", "不需要密钥的服务（如 Ollama）可以留空"),
                                    label: L("Key", "密钥"), isSecret: true, problem: APIKey.problem)]
        request.width = 480
        request.onAnswer = { [weak self] answer in
            self?.setAIEndpoint(address: answer.text, model: answer.secondText, key: answer.moreTexts.first.flatMap(APIKey.init), then: then)
        }
        ask(request)
    }

    /// Saves the service, its key in the Keychain first: the settings only say that there is one. A key belongs to the
    /// address it was typed for: with another service's address it is deleted, never sent there.
    func setAIEndpoint(address: String, model: String, key: APIKey?, then: (() -> Void)? = nil) {
        let address = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let next = address.isEmpty ? nil : AIEndpoint(address: address, model: model.trimmingCharacters(in: .whitespacesAndNewlines))
        if let next, next.account == nil { return showToast(L("This is not a web address", "这不是一个网址")) }
        let account = next?.account, before = settings.aiEndpoint?.account
        let hadKey = settings.aiHasKey, same = account == before
        let old = hadKey && !same ? before : nil
        let finish = { [weak self] (hasKey: Bool) in
            guard let self else { return }
            self.settings.aiEndpoint = next
            self.settings.aiUsesEndpoint = next != nil
            self.settings.aiHasKey = hasKey && next != nil
            self.settings.save()
            if next != nil { then?() }
        }
        guard key != nil || old != nil else { return finish(hadKey && same) }
        let keys = aiKeys
        Task { @MainActor [weak self] in
            do {
                if let key, let account { try await Task.detached { try keys.save(key, for: account) }.value }
            } catch {
                self?.showFailure(L("The key could not be saved", "密钥没能保存"), error)
                return
            }
            if let old {
                do { try await Task.detached { try keys.delete(old) }.value } catch {
                    self?.showToast(L("The old key could not be deleted: \(error.localizedDescription)", "旧的密钥没能删除：\(error.localizedDescription)"))
                }
            }
            finish(key != nil || (hadKey && same))
        }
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
        // With only a service set up there is none: it cannot look into the repository, nor answer in a terminal.
        guard AppEnvironment.canRunAI, AppEnvironment.hasTerminal, settings.offersReview else { return }
        let name = settings.aiCommand.map(AICommand.name(of:)) ?? "AI"
        menu.addItem(ClosureMenuItem(L("Review with \(name)", "用 \(name) 审查")) { [weak self, weak project] in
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
                let shown = await Task.detached { Withheld.fromDiff(commit) }.value
                let prompt = AICommand.reviewPrompt(commit: shown, chinese: Localization.isChinese)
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
