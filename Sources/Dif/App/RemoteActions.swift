import AppKit

/// Manage Remotes (#41): each repository's remotes, with buttons to edit or remove one and to add another. Every
/// change can be undone from its toast, and the list comes back after it.
extension AppStore {
    static let remotesDialogTag = "remotes"

    /// The repositories the list covers: those of the group in view (work trees aside, as they share their
    /// repository's remotes), or the current project.
    private var remoteRepositories: [Project] {
        if let folder = groupInView { return groupProjects(folder).filter { $0.worktreeOf == nil } }
        return currentProject.map { [$0] } ?? []
    }

    private var isShowingRemotes: Bool { popup == .dialog && dialog?.tag == Self.remotesDialogTag }

    /// Git ▸ Manage Remotes…
    func manageRemotes() {
        let projects = remoteRepositories
        guard !projects.isEmpty else { return }
        showRemotes(of: projects, folder: groupInView, force: true)
    }

    /// Reads the remotes of `projects` and lists them. Shown again after a change only while nothing else took the
    /// window meanwhile.
    private func showRemotes(of projects: [Project], folder: String?, force: Bool = false) {
        Task { @MainActor [weak self] in
            var lists: [(project: Project, remotes: [GitRemote])] = []
            for project in projects {
                do {
                    lists.append((project, try await Git.remoteList(in: project.url)))
                } catch {
                    self?.showFailure(L("Could not read the remotes of \(project.name)", "无法读取 \(project.name) 的远程仓库"), error)
                    return
                }
            }
            guard let self, force || self.popup == nil || self.isShowingRemotes else { return }
            self.ask(self.remotesRequest(lists, folder: folder))
        }
    }

    private func remotesRequest(_ lists: [(project: Project, remotes: [GitRemote])], folder: String?) -> DialogRequest {
        let projects = lists.map(\.project)
        let reopen: () -> Void = { [weak self] in self?.showRemotes(of: projects, folder: folder) }
        let edit = DialogRequest.ItemAction(symbol: "pencil", help: L("Edit…", "编辑…"))
        let remove = DialogRequest.ItemAction(symbol: "minus.circle", help: L("Remove…", "移除…"), destructive: true)
        let add = DialogRequest.ItemAction(symbol: "plus", help: L("Add Remote…", "添加远程仓库…"))

        var request = DialogRequest(style: .info, symbol: "network", title: "", confirmTitle: L("Done", "完成"), cancelTitle: nil)
        request.tag = Self.remotesDialogTag
        request.width = 580
        // What each line stands for: a repository (its header) or one of its remotes, and its address the other way.
        var lines: [(project: Project, remote: GitRemote?, other: RemoteAddress.Other?)] = []
        let grouped = lists.count > 1
        for (project, remotes) in lists {
            if grouped {
                let title = folder.map { groupTitle(project, in: $0) } ?? project.name
                request.items.append(.init(title: title, detail: remotes.isEmpty ? L("no remotes", "没有远程仓库") : "",
                                           isHeader: true, actions: [add]))
                lines.append((project, nil, nil))
            }
            for remote in remotes {
                let other = RemoteAddress.other(remote.url)
                let turn = other.map { DialogRequest.ItemAction(symbol: "arrow.left.arrow.right", help: Self.switchTitle(toSSH: $0.isSSH)) }
                request.items.append(.init(title: remote.name, detail: Self.remoteDetail(remote), symbol: "network",
                                           truncatesMiddle: true, actions: (turn.map { [$0] } ?? []) + [edit, remove]))
                lines.append((project, remote, other))
            }
        }
        if let only = lists.first, !grouped {
            request.title = L("Remotes of “\(only.project.name)”", "“\(only.project.name)”的远程仓库")
            request.message = only.remotes.isEmpty
                ? L("It has none yet. Add one to push and pull.", "还没有远程仓库。添加一个，才能推送和拉取。")
                : L("Where it fetches from and pushes to. A change here can be undone from its toast.",
                    "从哪里获取、推送到哪里。这里的修改都可以用提示里的“撤销”恢复。")
            request.alternateTitle = L("Add Remote…", "添加远程仓库…")
            request.onAlternate = { [weak self] in
                self?.askAddRemote(to: only.project, taken: only.remotes.map(\.name), place: nil, then: reopen)
            }
        } else {
            let name = folder.map { ($0 as NSString).lastPathComponent } ?? ""
            request.title = L("Remotes of the repositories in “\(name)”", "“\(name)”中各仓库的远程仓库")
            request.message = L("Where each fetches from and pushes to. A change here can be undone from its toast.",
                                "各仓库从哪里获取、推送到哪里。这里的修改都可以用提示里的“撤销”恢复。")
        }
        request.onItemAction = { [weak self] index, action in
            guard let self, lines.indices.contains(index) else { return }
            let (project, remote, other) = lines[index]
            let taken = lists.first { $0.project === project }?.remotes.map(\.name) ?? []
            let place = grouped ? folder.map { self.groupTitle(project, in: $0) } ?? project.name : nil
            guard let remote else { return self.askAddRemote(to: project, taken: taken, place: place, then: reopen) }
            // The button for the other way is there only when there is one.
            let shift = other == nil ? 1 : 0
            if action + shift == 0 {
                self.switchRemote(remote, in: project, then: reopen)
            } else if action + shift == 1 {
                self.askEditRemote(remote, taken: taken, in: project, place: place, then: reopen)
            } else {
                self.askRemoveRemote(remote, in: project, place: place, then: reopen)
            }
        }
        return request
    }

    /// A remote's line: its URL, and where pushes go when that is set apart.
    static func remoteDetail(_ remote: GitRemote) -> String {
        let url = remote.url.isEmpty ? L("no URL", "没有地址") : remote.url
        guard let push = remote.pushURL else { return url }
        return url + L(" · pushes to ", " · 推送到 ") + push
    }

    // MARK: Add

    private func askAddRemote(to project: Project, taken: [String], place: String?, then reopen: @escaping () -> Void) {
        var request = DialogRequest(style: .info, symbol: "plus.circle", title: L("Add a remote", "添加远程仓库"),
                                    confirmTitle: L("Add", "添加"))
        request.message = place.map { L("To \($0).", "添加到 \($0)。") } ?? ""
        request.input = .init(placeholder: taken.isEmpty ? "origin" : "upstream", text: taken.isEmpty ? "origin" : "",
                              label: L("Name", "名称"), problem: { Git.remoteNameProblem($0, taken: taken) })
        request.secondInput = .init(placeholder: L("https://… or git@…:…", "https://… 或 git@…:…"), label: L("URL", "地址"),
                                    problem: { Git.remoteURLProblem($0) })
        request.width = 520
        request.onAnswer = { [weak self] answer in self?.addRemote(answer.text, url: answer.secondText, to: project, then: reopen) }
        request.onCancel = reopen
        ask(request)
    }

    private func addRemote(_ name: String, url: String, to project: Project, then reopen: @escaping () -> Void) {
        runActivity(L("Adding the remote…", "正在添加远程仓库…"), in: project) { [weak self] in
            do {
                try await Git.addRemote(name, url: url, in: project.url)
                guard let self else { return }
                self.afterBranchesChanged(project)
                self.showToast(L("Added remote \(name)", "已添加远程仓库 \(name)"), action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
                    self?.undoRemoteChange(L("Undone · remote \(name) is gone", "已撤销 · 远程仓库 \(name) 已移除"), in: project, then: reopen) {
                        _ = try await Git.removeRemote(name, in: project.url)
                    }
                })
                reopen()
            } catch {
                self?.showFailure(L("Could not add the remote", "无法添加远程仓库"), error)
            }
        }
    }

    // MARK: SSH and HTTPS

    static func switchTitle(toSSH: Bool) -> String {
        toSSH ? L("Switch to SSH", "改用 SSH 地址") : L("Switch to HTTPS", "改用 HTTPS 地址")
    }

    /// The remote's address the other way (#205), for this repository alone: a submodule's in `.gitmodules` stays.
    private func switchRemote(_ remote: GitRemote, in project: Project, then reopen: @escaping () -> Void) {
        Task { @MainActor [weak self] in
            var name: String?
            if let host = RemoteAddress.sshHost(remote.url) { name = await Git.sshHostName(host, in: project.url) }
            guard let other = RemoteAddress.other(remote.url, resolving: { name ?? $0 }) else { return }
            self?.editRemote(remote, name: remote.name, url: other.url, in: project, then: reopen)
        }
    }

    // MARK: Edit

    private func askEditRemote(_ remote: GitRemote, taken: [String], in project: Project, place: String?,
                               then reopen: @escaping () -> Void) {
        var request = DialogRequest(style: .info, symbol: "pencil", title: L("Edit remote “\(remote.name)”", "编辑远程仓库“\(remote.name)”"),
                                    confirmTitle: L("Save", "保存"))
        var notes: [String] = []
        if let place { notes.append(L("In \(place).", "在 \(place) 中。")) }
        if let push = remote.pushURL {
            notes.append(L("Pushes go to \(push), set apart; that stays as it is.", "推送单独设置为 \(push)，不会改变。"))
        }
        request.message = notes.joined(separator: " ")
        let others = taken.filter { $0 != remote.name }
        request.input = .init(placeholder: remote.name, text: remote.name, label: L("Name", "名称"),
                              problem: { Git.remoteNameProblem($0, taken: others) })
        request.secondInput = .init(placeholder: L("https://… or git@…:…", "https://… 或 git@…:…"), text: remote.url,
                                    label: L("URL", "地址"), problem: { Git.remoteURLProblem($0) })
        request.width = 520
        request.onAnswer = { [weak self] answer in
            self?.editRemote(remote, name: answer.text, url: answer.secondText, in: project, then: reopen)
        }
        request.onCancel = reopen
        ask(request)
    }

    private func editRemote(_ remote: GitRemote, name: String, url: String, in project: Project, then reopen: @escaping () -> Void) {
        let renamed = name != remote.name, moved = url != remote.url
        guard renamed || moved else { return reopen() }
        runActivity(L("Changing the remote…", "正在修改远程仓库…"), in: project) { [weak self] in
            do {
                if renamed { try await Git.renameRemote(remote.name, to: name, in: project.url) }
                if moved { try await Git.setRemoteURL(name, url: url, in: project.url) }
                guard let self else { return }
                self.afterBranchesChanged(project)
                let text = renamed && moved ? L("Renamed \(remote.name) to \(name) and changed its URL", "已把 \(remote.name) 改名为 \(name)，并修改了地址")
                    : renamed ? L("Renamed remote \(remote.name) to \(name)", "已把远程仓库 \(remote.name) 改名为 \(name)")
                    : L("Changed the URL of \(name)", "已修改 \(name) 的地址")
                self.showToast(text, action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
                    self?.undoRemoteChange(L("Undone · \(remote.name) is as it was", "已撤销 · \(remote.name) 已恢复原样"), in: project, then: reopen) {
                        if moved {
                            if remote.url.isEmpty {
                                _ = try await Git.run(["config", "--local", "--unset-all", "remote.\(name).url"], in: project.url, okStatuses: [0, 5])
                            } else {
                                try await Git.setRemoteURL(name, url: remote.url, in: project.url)
                            }
                        }
                        if renamed { try await Git.renameRemote(name, to: remote.name, in: project.url) }
                    }
                })
                reopen()
            } catch {
                // A rename that went through before the URL could not change: the lists show what is there now.
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not change the remote", "无法修改远程仓库"), error)
            }
        }
    }

    // MARK: Remove

    private func askRemoveRemote(_ remote: GitRemote, in project: Project, place: String?, then reopen: @escaping () -> Void) {
        let there = remote.url.isEmpty ? L("The repository it names", "它指向的仓库") : remote.url
        var message = L("This clone forgets it and its remote branches (\(remote.name)/…), and branches that track it stop tracking. \(there) is not touched. Undo in the toast brings it all back.",
                        "这个仓库会忘掉它和它的远程分支（\(remote.name)/…），跟踪它的分支不再跟踪。\(there) 不受影响。可以用提示里的“撤销”全部恢复。")
        if let place { message = L("In \(place). ", "在 \(place) 中。") + message }
        var request = DialogRequest(style: .destructive, symbol: "minus.circle", title: L("Remove remote “\(remote.name)”?", "移除远程仓库“\(remote.name)”？"),
                                    message: message, confirmTitle: L("Remove", "移除"))
        request.onConfirm = { [weak self] in self?.removeRemote(remote, from: project, then: reopen) }
        request.onCancel = reopen
        ask(request)
    }

    private func removeRemote(_ remote: GitRemote, from project: Project, then reopen: @escaping () -> Void) {
        runActivity(L("Removing the remote…", "正在移除远程仓库…"), in: project) { [weak self] in
            do {
                let removed = try await Git.removeRemote(remote.name, in: project.url)
                guard let self else { return }
                self.afterBranchesChanged(project)
                self.showToast(L("Removed remote \(remote.name)", "已移除远程仓库 \(remote.name)"), action: ToastAction(title: L("Undo", "撤销")) { [weak self] in
                    self?.undoRemoteChange(L("Undone · remote \(remote.name) is back", "已撤销 · 远程仓库 \(remote.name) 已恢复"), in: project, then: reopen) {
                        try await Git.restoreRemote(removed, in: project.url)
                    }
                })
                reopen()
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not remove the remote", "无法移除远程仓库"), error)
            }
        }
    }

    // MARK: Undo

    /// Takes a change back; the list, if it is showing, follows.
    private func undoRemoteChange(_ done: String, in project: Project, then reopen: @escaping () -> Void,
                                  _ work: @escaping @MainActor () async throws -> Void) {
        runActivity(L("Undoing…", "正在撤销…"), in: project) { [weak self] in
            do {
                try await work()
                guard let self else { return }
                self.afterBranchesChanged(project)
                self.showToast(done)
                if self.isShowingRemotes { reopen() }
            } catch {
                self?.afterBranchesChanged(project)
                self?.showFailure(L("Could not undo", "无法撤销"), error)
            }
        }
    }
}
