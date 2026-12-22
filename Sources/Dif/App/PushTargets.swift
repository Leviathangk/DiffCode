import AppKit

extension Git {
    /// A branch on a remote: "origin", "feature/login".
    struct RemoteBranch: Hashable {
        var remote: String
        var branch: String

        /// "origin/feature/login", as git writes it.
        var name: String { remote + "/" + branch }
        /// Where the last fetch left it.
        var ref: String { "refs/remotes/" + name }
    }

    /// The branch on a remote that `branch` follows; nil for none, or for one in this repository itself.
    static func followedBranch(of branch: String, in dir: URL) async -> RemoteBranch? {
        await upstreamTarget(of: branch, in: dir).map { RemoteBranch(remote: $0.remote, branch: $0.branch) }
    }
}

/// What a branch on a remote is picked for (#143): to push a local branch to, or to pull into the one checked out.
enum RemoteBranchUse: Hashable {
    case push(local: String)
    case pull
}

/// Pushing to and pulling from any branch on a remote, not only the one the branch follows (#143): the dialogs' line
/// that names the branch, the picker it opens, and what is asked once another one is picked.
extension AppStore {
    /// The line of the push dialog that says where to, and changes it.
    func pushTarget(_ name: String, from local: String, in project: Project) -> DialogRequest.Target {
        DialogRequest.Target(label: L("To", "推送到"), title: name) { [weak self] in self?.pickRemoteBranch(for: .push(local: local), in: project) }
    }

    /// For the messages that say there is nothing to push: the way to another branch.
    func pushElsewhere(_ local: String, in project: Project) -> ToastAction {
        ToastAction(title: L("Push to Another Branch…", "推送到其他分支…")) { [weak self] in self?.pickRemoteBranch(for: .push(local: local), in: project) }
    }

    func pickRemoteBranch(for use: RemoteBranchUse, in project: Project) {
        quickOpen.remoteUse = use
        quickOpen.remoteProjectID = project.id
        if popup == .quickOpen { dismissPopup() }
        showQuickOpen(.remoteBranches)
    }

    /// The picker's answer.
    func remoteBranchPicked(_ target: Git.RemoteBranch, for use: RemoteBranchUse, in project: Project) {
        switch use {
        case .push(let local): push(local, to: target, in: project)
        case .pull: askToPull(from: target, in: project)
        }
    }

    // MARK: Pushing

    /// Pushes `local` (checked out or not) to `target` once the commits it sends are confirmed. The branch goes on
    /// following the one it did, unless the box is ticked; one that follows none yet has it ticked.
    func push(_ local: String, to target: Git.RemoteBranch, in project: Project) {
        Task { @MainActor [weak self] in
            let root = project.url
            let followed = await Git.followedBranch(of: local, in: root)
            guard let self else { return }
            let isHead = project.status.branch == local
            // Back to the one it follows: the plain push, which can also force.
            if isHead, followed == target, project.status.upstream != nil { return self.push(in: project) }
            let from = "refs/heads/" + local
            let exists = await Git.resolveCommit(target.ref, in: root) != nil
            let incoming = exists ? await Git.commits("\(from)..\(target.ref)", in: root, limit: 50) : []
            guard incoming.isEmpty else { return self.offerToPullFirst(incoming, local: local, isHead: isHead, target: target, in: project) }
            let commits = exists ? await Git.commits("\(target.ref)..\(from)", in: root, limit: 50)
                                 : await Git.commits(from, "--not", "--remotes=" + target.remote, in: root, limit: 50)
            guard !exists || !commits.isEmpty else {
                self.showToast(L("Nothing to push · \(local) is level with \(target.name)", "没有要推送的提交 · \(local) 与 \(target.name) 一致"),
                               action: self.pushElsewhere(local, in: project))
                return
            }
            let title: String
            if !exists {
                title = L("Push \(local) to the new branch \(target.name)?", "把 \(local) 推送到新分支 \(target.name)？")
            } else {
                title = commits.count == 1 ? L("Push 1 commit of \(local) to \(target.name)?", "把 \(local) 的 1 个提交推送到 \(target.name)？")
                                           : L("Push \(commits.count) commits of \(local) to \(target.name)?", "把 \(local) 的 \(commits.count) 个提交推送到 \(target.name)？")
            }
            var request = DialogRequest(style: .info, symbol: "arrow.up.circle", title: title, confirmTitle: L("Push", "推送"))
            if !exists { request.message = L("\(target.name) does not exist yet: it is created.", "\(target.name) 还不存在，会创建它。") }
            request.target = self.pushTarget(target.name, from: local, in: project)
            if followed != target {
                let now = followed.map { L(" (now \($0.name))", "（现在跟踪 \($0.name)）") } ?? ""
                request.option = .init(title: L("\(local) follows this branch from now on", "\(local) 以后跟踪这个分支") + now, isOn: followed == nil)
            }
            if !commits.isEmpty {
                let base = exists ? target.ref : nil
                let list = await self.pushItems(commits, base: base, head: from, in: project)
                request.items = list.items
                request.hiddenCount = list.hidden
                request.width = 520
                request.alternateTitle = L("View Changes", "查看改动")
                request.onAlternate = { [weak self] in
                    self?.showPushedCommits(commits.map(\.hash), include: from, exclude: base ?? commits.last?.parents.first,
                                            includeTitle: local, excludeTitle: target.name, in: project, push: .init(local: local, target: target))
                }
            }
            request.onAnswer = { [weak self] answer in
                self?.performPush(local, to: target, setUpstream: answer.option, isHead: isHead, in: project)
            }
            self.ask(request)
        }
    }

    /// The remote's branch has commits the local one lacks, so git would turn the push away. There is no force here:
    /// that is offered only for the branch it follows.
    private func offerToPullFirst(_ incoming: [Commit], local: String, isHead: Bool, target: Git.RemoteBranch, in project: Project) {
        var request = DialogRequest(style: .caution, symbol: "arrow.triangle.branch",
                                    title: L("\(target.name) has commits \(local) does not", "\(target.name) 有 \(local) 没有的提交"),
                                    message: isHead
                                        ? L("The remote would turn the push away. Pull the commits below into \(local) first, then push.",
                                            "直接推送会被远程拒绝。请先把下面这些提交拉取到 \(local)，再推送。")
                                        : L("The remote would turn the push away. Check out \(local), pull the commits below into it, then push.",
                                            "直接推送会被远程拒绝。请先检出 \(local)，把下面这些提交拉取进来，再推送。"),
                                    confirmTitle: isHead ? L("Pull", "拉取") : L("OK", "好"))
        if !isHead { request.cancelTitle = nil }
        request.target = pushTarget(target.name, from: local, in: project)
        request.items = incoming.prefix(5).map { DialogRequest.Item(title: $0.subject, detail: $0.shortHash, symbol: "smallcircle.filled.circle") }
        request.hiddenCount = max(0, incoming.count - 5)
        if isHead { request.onConfirm = { [weak self] in self?.pull(in: project, from: target) } }
        ask(request)
    }

    private func performPush(_ local: String, to target: Git.RemoteBranch, setUpstream: Bool, isHead: Bool, in project: Project) {
        runActivity(L("Pushing \(local)…", "正在推送 \(local)…"), cancellable: true, in: project) { [weak self] in
            do {
                try await Git.pushBranch(local, to: target.remote, as: target.branch, setUpstream: setUpstream, in: project.url)
                self?.endPushedCommits(in: project)
                self?.afterBranchesChanged(project)
                self?.showToast(setUpstream ? L("Pushed \(local) to \(target.name), which it follows now", "已把 \(local) 推送到 \(target.name)，以后跟踪它")
                                            : L("Pushed \(local) to \(target.name)", "已把 \(local) 推送到 \(target.name)"))
            } catch is CancellationError {
                self?.afterBranchesChanged(project)
            } catch {
                guard let self else { return }
                self.afterBranchesChanged(project)
                guard let failure = error as? Git.Failure, Git.isRejectedAsBehind(failure.message) else {
                    return self.showFailure(L("Push failed", "推送失败"), error, note: self.remoteNote(error))
                }
                guard isHead else {
                    return self.showFailure(L("Push failed", "推送失败"), error,
                                            note: L("\(target.name) has commits \(local) doesn't. Check out \(local) and pull them first, then push again.",
                                                    "\(target.name) 有 \(local) 没有的提交。请先检出 \(local) 并拉取它们，再推送。"))
                }
                var request = DialogRequest(style: .caution, symbol: "arrow.down.circle",
                                            title: L("Push rejected: \(target.name) has commits you don't have", "推送被拒绝：\(target.name) 有你本地没有的提交"),
                                            message: L("Pull them first, then push again.", "请先拉取，再推送。"),
                                            confirmTitle: L("Pull", "拉取"))
                request.output = failure.message
                request.onConfirm = { [weak self] in self?.pull(in: project, from: target) }
                self.ask(request)
            }
        }
    }

    // MARK: Pulling

    /// Update Project from a menu or its shortcut: says where from, which can be changed, and pulls on ↩. The buttons
    /// that name the commits waiting (↓3) pull at once. A branch that follows none goes straight to picking one.
    /// - Parameter source: nil for the branch it follows.
    func askToPull(from source: Git.RemoteBranch? = nil, in project: Project? = nil) {
        guard let project = project ?? currentProject else { return }
        guard let branch = project.status.branch else {
            showToast(L("No branch is checked out (detached HEAD) · nothing to pull into", "当前不在任何分支上（游离 HEAD）· 无法拉取"))
            return
        }
        if let operation = project.status.operation {
            showToast(L("Finish or abort the \(operation.command) first", "请先完成或中止当前的 \(operation.command)"))
            return
        }
        Task { @MainActor [weak self] in
            let root = project.url
            var source = source
            if source != nil, project.status.upstream != nil, await Git.followedBranch(of: branch, in: root) == source { source = nil }
            guard let self else { return }
            guard let name = source?.name ?? project.status.upstream else {
                if await Git.remotes(in: root).isEmpty {
                    self.showToast(L("This repository has no remote to pull from", "这个仓库没有可拉取的远程"))
                } else {
                    self.pickRemoteBranch(for: .pull, in: project)
                }
                return
            }
            let incoming = if let source { await Git.commits("HEAD..\(source.ref)", in: root, limit: 50) } else { await Git.incomingCommits(in: root) }
            var request = DialogRequest(style: .info, symbol: "arrow.down.circle",
                                        title: L("Pull \(name) into \(branch)?", "把 \(name) 拉取到 \(branch)？"), confirmTitle: L("Pull", "拉取"))
            request.message = incoming.isEmpty
                ? L("Nothing new as of the last fetch. The pull fetches first.", "上次获取时没有新提交，拉取时会先重新获取。")
                : L("New as of the last fetch. The pull fetches first, so there may be more.", "下面是上次获取时的新提交；拉取时会先重新获取，可能还有更多。")
            if source != nil, let upstream = project.status.upstream {
                request.message += L(" \(branch) goes on following \(upstream).", "\(branch) 仍然跟踪 \(upstream)。")
            }
            request.target = DialogRequest.Target(label: L("From", "来自"), title: name) { [weak self] in self?.pickRemoteBranch(for: .pull, in: project) }
            request.items = incoming.prefix(5).map { DialogRequest.Item(title: $0.subject, detail: $0.shortHash, symbol: "smallcircle.filled.circle") }
            request.hiddenCount = max(0, incoming.count - 5)
            request.onConfirm = { [weak self, source] in self?.pull(in: project, from: source) }
            self.ask(request)
        }
    }
}

extension QuickOpenModel {
    /// What the picker of remote branches lists: for a push, the remotes' branches of its own name that do not exist yet
    /// (`local`), then `existing` as they come; and, once something is typed that names none of them, that as a new one.
    nonisolated static func newRemoteBranches(for use: RemoteBranchUse, typed: String, existing: Set<String>, remotes: [String]) -> [Git.RemoteBranch] {
        guard case .push(let local) = use else { return [] }
        let first = Git.defaultRemote(remotes)
        let ordered = remotes.filter { $0 == first } + remotes.filter { $0 != first }
        let targets: [Git.RemoteBranch]
        if typed.isEmpty {
            targets = ordered.map { Git.RemoteBranch(remote: $0, branch: local) }
        } else if let named = Git.splitRemoteBranch(typed, remotes: remotes) {
            targets = [Git.RemoteBranch(remote: named.remote, branch: named.branch)]
        } else {
            targets = ordered.map { Git.RemoteBranch(remote: $0, branch: typed) }
        }
        return targets.filter { !existing.contains($0.name) && Git.branchNameProblem($0.branch, existing: []) == nil }
    }
}
