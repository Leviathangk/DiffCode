import AppKit

/// Tags, pushing any local branch, archives of a commit, and the web page that starts a pull request (#33), from the
/// Log's and the Git graph's menus.
extension AppStore {
    // MARK: Tags

    /// "New Tag…" (#158): at the commit that is checked out. The Log's and the graph's menus tag any other.
    func newTag() {
        guard let project = currentProject else { return }
        Task { @MainActor [weak self] in
            guard let head = await Git.commit("HEAD", in: project.url) else {
                self?.showToast(project.status.isInitial ? L("There are no commits yet", "还没有提交")
                                                         : L("Could not read the last commit", "无法读取上次提交"))
                return
            }
            self?.newTag(at: head, in: project)
        }
    }

    /// "New Tag Here…": a tag with just a name, as the IDE's; it can go to the remote straight away.
    func newTag(at commit: Commit, in project: Project) {
        Task { @MainActor [weak self] in
            let root = project.url
            async let refs = (try? await Git.refs(in: root)) ?? []
            async let remotes = Git.remotes(in: root)
            let existing = Set(await refs.filter { $0.kind == .tag }.map(\.shortName))
            let remote = Git.defaultRemote(await remotes)
            guard let self else { return }
            var request = DialogRequest(style: .info, symbol: "tag",
                                        title: L("New Tag at \(commit.shortHash)", "在 \(commit.shortHash) 新建标签"),
                                        message: commit.subject, confirmTitle: L("Create", "创建"))
            request.input = .init(placeholder: L("Tag name", "标签名"), problem: { Git.tagNameProblem($0, existing: existing) })
            if let remote { request.option = .init(title: L("Push it to \(remote)", "同时推送到 \(remote)")) }
            request.onAnswer = { [weak self] answer in
                let name = answer.text.trimmingCharacters(in: .whitespaces)
                self?.createTag(name, at: commit, pushTo: answer.option ? remote : nil, in: project)
            }
            self.ask(request)
        }
    }

    private func createTag(_ name: String, at commit: Commit, pushTo remote: String?, in project: Project) {
        runActivity(L("Creating \(name)…", "正在创建 \(name)…"), cancellable: remote != nil, in: project) { [weak self] in
            let root = project.url
            do {
                try await Git.createTag(name, at: commit.hash, in: root)
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not create \(name)", "无法创建 \(name)"), error)
                return
            }
            guard let remote else {
                self?.afterBranchesChanged(project)
                self?.showToast(L("Created the tag \(name) at \(commit.shortHash)", "已在 \(commit.shortHash) 创建标签 \(name)"),
                                action: ToastAction(title: L("Undo", "撤销")) { [weak self] in self?.removeTag(name, in: project) })
                return
            }
            do {
                try await Git.pushTag(name, remote: remote, in: root)
                guard let self else { return }
                self.afterBranchesChanged(project)
                self.showToast(L("Created the tag \(name) and pushed it to \(remote)", "已创建标签 \(name) 并推送到 \(remote)"))
            } catch is CancellationError {
                self?.afterBranchesChanged(project)
            } catch {
                guard let self else { return }
                self.afterBranchesChanged(project)
                self.showFailure(L("Created \(name), but could not push it to \(remote)", "已创建 \(name)，但无法推送到 \(remote)"), error,
                                 note: self.remoteNote(error))
            }
        }
    }

    /// Undo after a tag was created here: it goes again.
    private func removeTag(_ name: String, in project: Project) {
        runActivity(L("Deleting \(name)…", "正在删除 \(name)…"), in: project) { [weak self] in
            do {
                try await Git.deleteTag(name, in: project.url)
                self?.afterBranchesChanged(project)
                self?.showToast(L("Undone · the tag \(name) is gone", "已撤销 · 标签 \(name) 已删除"))
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not delete \(name)", "无法删除 \(name)"), error)
            }
        }
    }

    /// Deletes a tag here (not on any remote); Undo in the toast puts it back, message and all.
    func deleteTag(_ ref: GitRef, in project: Project) {
        guard ref.kind == .tag else { return }
        let name = ref.shortName
        runActivity(L("Deleting \(name)…", "正在删除 \(name)…"), in: project) { [weak self] in
            let root = project.url
            let object = await Git.tagObject(name, in: root)
            do {
                try await Git.deleteTag(name, in: root)
                guard let self else { return }
                self.afterBranchesChanged(project)
                if let object {
                    self.showToast(L("Deleted the tag \(name)", "已删除标签 \(name)"), action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
                        self?.restoreTag(name, object: object, in: project)
                    })
                } else {
                    self.showToast(L("Deleted the tag \(name)", "已删除标签 \(name)"))
                }
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not delete \(name)", "无法删除 \(name)"), error)
            }
        }
    }

    private func restoreTag(_ name: String, object: String, in project: Project) {
        runActivity(L("Restoring \(name)…", "正在恢复 \(name)…"), in: project) { [weak self] in
            do {
                try await Git.restoreTag(name, object: object, in: project.url)
                self?.afterBranchesChanged(project)
                self?.showToast(L("Restored the tag \(name)", "已恢复标签 \(name)"))
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not restore \(name)", "无法恢复 \(name)"), error)
            }
        }
    }

    func pushTag(_ ref: GitRef, to remote: String, in project: Project) {
        guard ref.kind == .tag else { return }
        let name = ref.shortName
        runActivity(L("Pushing \(name)…", "正在推送 \(name)…"), cancellable: true, in: project) { [weak self] in
            do {
                try await Git.pushTag(name, remote: remote, in: project.url)
                self?.afterBranchesChanged(project)
                self?.showToast(L("Pushed the tag \(name) to \(remote)", "已把标签 \(name) 推送到 \(remote)"))
            } catch is CancellationError {
                self?.afterBranchesChanged(project)
            } catch {
                guard let self else { return }
                self.afterBranchesChanged(project)
                let exists = (error as? Git.Failure)?.message.contains("already exists") == true
                self.showFailure(L("Could not push \(name)", "无法推送 \(name)"), error,
                                 note: exists ? L("\(remote) has a tag of that name at another commit. DiffCode doesn't replace it.",
                                                  "\(remote) 上已有同名标签，指向别的提交。DiffCode 不会替换它。") : self.remoteNote(error))
            }
        }
    }

    /// Deletes a tag on a remote, for everyone, once confirmed; the tag here stays.
    func deleteRemoteTag(_ ref: GitRef, from remote: String, in project: Project) {
        guard ref.kind == .tag else { return }
        let name = ref.shortName
        var request = DialogRequest(style: .destructive, symbol: "trash",
                                    title: L("Delete the tag \(name) from \(remote)?", "从 \(remote) 删除标签 \(name)？"),
                                    message: L("The tag goes away on the server, for everyone who uses it. The tag here stays.",
                                               "服务器上的这个标签会被删除，所有使用它的人都会受影响。本地的标签保留。"),
                                    confirmTitle: L("Delete", "删除"))
        request.onConfirm = { [weak self] in
            self?.runActivity(L("Deleting \(name)…", "正在删除 \(name)…"), cancellable: true, in: project) { [weak self] in
                do {
                    try await Git.deleteRemoteTag(name, remote: remote, in: project.url)
                    self?.afterBranchesChanged(project)
                    self?.showToast(L("Deleted the tag \(name) from \(remote)", "已从 \(remote) 删除标签 \(name)"))
                } catch is CancellationError {
                    self?.afterBranchesChanged(project)
                } catch {
                    guard let self else { return }
                    self.afterBranchesChanged(project)
                    self.showFailure(L("Could not delete \(name) from \(remote)", "无法从 \(remote) 删除 \(name)"), error, note: self.remoteNote(error))
                }
            }
        }
        ask(request)
    }

    // MARK: Pushing a branch

    /// "Push…" on a local branch: the one checked out pushes as Git ▸ Push does; another goes to its upstream, or with
    /// none to the remote under its own name (followed from then on), once the commits it sends are confirmed.
    func pushBranch(_ ref: GitRef, in project: Project) {
        guard ref.kind == .local else { return }
        guard !ref.isHead else { return push(in: project) }
        let local = ref.shortName
        Task { @MainActor [weak self] in
            let root = project.url
            let remotes = await Git.remotes(in: root)
            let upstream = ref.upstream.flatMap { ref.upstreamGone ? nil : Git.splitRemoteBranch($0, remotes: remotes) }
            guard let self else { return }
            guard let target = upstream ?? Git.defaultRemote(remotes).map({ ($0, local) }) else {
                if remotes.isEmpty {
                    self.showToast(L("This repository has no remote to push to", "这个仓库没有可推送的远程"))
                } else {
                    self.pickRemoteBranch(for: .push(local: local), in: project)
                }
                return
            }
            let destination = "\(target.0)/\(target.1)"
            let commits = upstream != nil ? await Git.commits("\(destination)..\(ref.name)", in: root, limit: 50)
                                          : await Git.commits(ref.name, "--not", "--remotes=\(target.0)", in: root, limit: 50)
            if upstream != nil {
                if ref.behind > 0 {
                    self.showToast(L("\(destination) has commits \(local) doesn't · update \(local) first", "\(destination) 有 \(local) 没有的提交 · 请先更新 \(local)"),
                                   action: self.pushElsewhere(local, in: project))
                    return
                }
                guard !commits.isEmpty else {
                    self.showToast(L("Nothing to push · \(local) is level with \(destination)", "没有要推送的提交 · \(local) 与 \(destination) 一致"),
                                   action: self.pushElsewhere(local, in: project))
                    return
                }
            }
            let title: String
            if upstream == nil {
                title = L("Push \(local) to \(target.0)?", "把 \(local) 推送到 \(target.0)？")
            } else {
                title = commits.count == 1 ? L("Push 1 commit of \(local) to \(destination)?", "把 \(local) 的 1 个提交推送到 \(destination)？")
                                           : L("Push \(commits.count) commits of \(local) to \(destination)?", "把 \(local) 的 \(commits.count) 个提交推送到 \(destination)？")
            }
            var request = DialogRequest(style: .info, symbol: "arrow.up.circle", title: title, confirmTitle: L("Push", "推送"))
            if upstream == nil {
                request.message = L("\(destination) is created if it does not exist yet, and \(local) follows it from now on.",
                                    "如果 \(destination) 还不存在，会创建它；此后 \(local) 跟踪它。")
            }
            request.target = self.pushTarget(destination, from: local, in: project)
            // The commits and the files they change (#96), and a way to look at the changes in the Log first.
            if !commits.isEmpty {
                let base = upstream == nil ? nil : "refs/remotes/\(destination)"
                let list = await self.pushItems(commits, base: base, head: ref.name, in: project)
                request.items = list.items
                request.hiddenCount = list.hidden
                request.width = 520
                request.alternateTitle = L("View Changes", "查看改动")
                request.onAlternate = { [weak self] in
                    self?.showPushedCommits(commits.map(\.hash), include: ref.name, exclude: base ?? commits.last?.parents.first,
                                           includeTitle: local, excludeTitle: destination, in: project,
                                           push: .init(local: local, target: .init(remote: target.0, branch: target.1)))
                }
            }
            request.onConfirm = { [weak self] in
                self?.runActivity(L("Pushing \(local)…", "正在推送 \(local)…"), cancellable: true, in: project) { [weak self] in
                    do {
                        try await Git.pushBranch(local, to: target.0, as: target.1, setUpstream: upstream == nil, in: root)
                        self?.endPushedCommits(in: project)
                        self?.afterBranchesChanged(project)
                        self?.showToast(L("Pushed \(local) to \(destination)", "已把 \(local) 推送到 \(destination)"))
                    } catch is CancellationError {
                        self?.afterBranchesChanged(project)
                    } catch {
                        guard let self else { return }
                        self.afterBranchesChanged(project)
                        let behind = (error as? Git.Failure).map { Git.isRejectedAsBehind($0.message) } ?? false
                        self.showFailure(L("Push failed", "推送失败"), error,
                                         note: behind ? L("\(destination) has commits \(local) doesn't. Update \(local) first, then push again.",
                                                          "\(destination) 有 \(local) 没有的提交。请先更新 \(local)，再推送。") : self.remoteNote(error))
                    }
                }
            }
            self.ask(request)
        }
    }

    // MARK: Archives

    /// "Export Archive…": the files of a commit, branch or tag as a .zip (or .tar.gz, by the name typed).
    func exportArchive(_ revision: String, title: String, in project: Project) {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.zip, .gzip, .archive]
        panel.allowsOtherFileTypes = true
        panel.canCreateDirectories = true
        panel.isExtensionHidden = false
        let safe = title.replacingOccurrences(of: "/", with: "-")
        panel.nameFieldStringValue = "\(project.url.lastPathComponent)-\(safe).zip"
        panel.prompt = L("Export", "导出")
        panel.message = L("Name it .tar.gz for a tarball.", "文件名以 .tar.gz 结尾则导出为 tar.gz。")
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .OK, let url = panel.url else { return }
            self?.writeArchive(revision, title: title, to: url, in: project)
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    private func writeArchive(_ revision: String, title: String, to url: URL, in project: Project) {
        runActivity(L("Exporting \(title)…", "正在导出 \(title)…"), in: project) { [weak self] in
            do {
                try await Git.archive(revision, to: url, in: project.url)
                self?.showToast(L("Exported \(title) to \(url.lastPathComponent)", "已把 \(title) 导出到 \(url.lastPathComponent)"),
                                action: ToastAction(title: L("Show", "显示")) { NSWorkspace.shared.activateFileViewerSelecting([url]) })
            } catch {
                self?.showFailure(L("Could not export \(title)", "无法导出 \(title)"), error)
            }
        }
    }

    // MARK: Pull requests

    /// The remote branch a pull request from `ref` would start from, and the page that opens one: for a remote branch
    /// itself, for a local branch the one it follows. Nil when its remote is not on a host whose pages are known.
    nonisolated static func pullRequestPage(for ref: GitRef, remoteURLs: [String: String]) -> URL? {
        let remoteBranch: String
        switch ref.kind {
        case .remote: remoteBranch = ref.shortName
        case .local:
            guard let upstream = ref.upstream, !ref.upstreamGone else { return nil }
            remoteBranch = upstream
        case .tag: return nil
        }
        guard let (remote, branch) = Git.splitRemoteBranch(remoteBranch, remotes: Array(remoteURLs.keys)), branch != "HEAD",
              let url = remoteURLs[remote] else { return nil }
        return Git.pullRequestURL(remoteURL: url, branch: branch)
    }
}
