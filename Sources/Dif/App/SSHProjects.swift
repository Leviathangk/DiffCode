import AppKit

/// Adding a repository on another computer (#13): typed as `me@server:/srv/app`, reached with the system's ssh and the
/// user's keys, then listed like any other project.
extension AppStore {
    static let lastSSHLocationKey = "lastSSHLocation"

    func presentAddSSHProject() {
        var request = DialogRequest(style: .info, symbol: "network",
                                    title: L("Add a Repository over SSH", "通过 SSH 添加仓库"),
                                    confirmTitle: L("Add", "添加"))
        request.message = L("The computer and the folder, as for scp: me@server:/srv/app (on Windows, me@pc:D:/code/app). A port goes in an address: ssh://me@server:2222/srv/app. A folder holding several repositories adds them all. \(appName) logs in with your SSH keys and agent and ~/.ssh/config.",
                            "电脑和文件夹，写法和 scp 一样：me@server:/srv/app（Windows 电脑写成 me@pc:D:/code/app）。带端口时写成 ssh://me@server:2222/srv/app。填一个装着几个仓库的文件夹，会把它们都加进来。\(appName) 用你的 SSH 密钥、agent 和 ~/.ssh/config 登录。")
        request.input = .init(placeholder: "me@server:/srv/app",
                              text: UserDefaults.standard.string(forKey: Self.lastSSHLocationKey) ?? "",
                              problem: { SSHLocation(parsing: $0) == nil ? L("Type a computer and a folder: me@server:/srv/app", "请写电脑和文件夹：me@server:/srv/app") : nil })
        request.onSubmit = { [weak self] text in self?.addSSHProject(text) }
        ask(request)
    }

    func addSSHProject(_ text: String) {
        guard let location = SSHLocation(parsing: text) else { return }
        UserDefaults.standard.set(text.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Self.lastSSHLocationKey)
        showToast(L("Connecting to \(location.target.label)…", "正在连接 \(location.target.label)…"))
        // Asked for now: whatever failed before is tried again.
        SSH.retry(location.target)
        Task { @MainActor in
            do {
                // Asked before going in, so a missing folder is told apart from one we may not enter, in our words rather than the shell's.
                let folder = location.shellWord
                let reply = try await SSH.run("[ -d \(folder) ] || exit 3; cd -- \(folder) 2>/dev/null || exit 4; git rev-parse --show-toplevel --show-prefix",
                                              on: location.target)
                // The repository, and on a line of its own where in it the folder is: nothing for its own.
                let found = String(decoding: reply.output, as: UTF8.self).components(separatedBy: .newlines).filter { !$0.isEmpty }
                let top = found.first ?? "", inside = found.count > 1 ? found[1] : ""
                guard reply.status == 0, SSH.isAbsolutePath(top) else {
                    let said = reply.errorText
                    // A plain folder holding several repositories, as a workspace usually is: those inside it.
                    // git says 128 for "not a repository".
                    if reply.status == 128, !location.fromHome {
                        let folder = URL.ssh(location.target, path: location.path)
                        let inside = await SSH.nestedRepositories(in: folder, maxDepth: self.settings.scanDepth)
                        if !inside.isEmpty { return self.addSSHWorkspace(folder, repositories: inside, label: location.label) }
                    }
                    if reply.status == 3 {
                        self.showSSHProblem(L("There is no folder \(location.label).", "没有文件夹 \(location.label)。"), detail: "")
                    } else if reply.status == 4 {
                        self.showSSHProblem(L("No permission to open the folder \(location.label).", "没有权限打开文件夹 \(location.label)。"), detail: "")
                    } else if reply.status == 127 {
                        self.showSSHProblem(L("git is not installed on \(location.target.label), or not on the PATH.",
                                              "\(location.target.label) 上没有安装 git，或者它不在 PATH 里。"), detail: said)
                    } else if let refusal = Git.parseRefusal(said) {
                        self.showSSHProblem(L("Git can't open \(location.label): \(refusal.message)", "Git 无法打开 \(location.label)：\(refusal.message)"),
                                            detail: refusal.trustCommand ?? "")
                    } else {
                        self.showSSHProblem(L("No Git repository at \(location.label).", "\(location.label) 没有 Git 仓库。"), detail: "")
                    }
                    return
                }
                let url = URL.ssh(location.target, path: top)
                if let existing = self.projects.first(where: { $0.key == url.projectKey }) {
                    // A work tree git listed (#166), now added by hand: it stays whatever happens to the list.
                    existing.isDerived = false
                    self.select(existing)
                    self.persistProjects()
                    self.showToast(L("Already in the list", "已经在列表里了"))
                    self.narrow(toChosen: [(url, inside.hasSuffix("/") ? String(inside.dropLast()) : inside)])
                    // One added before may hold repositories that are not listed yet (#125).
                    self.listAgain(inside: existing.key)
                    self.lookInside([existing])
                    return
                }
                let project = Project(url: url)
                self.addInstalled(project)
                self.select(project)
                self.persistProjects()
                self.showToast(L("Added \(url.displayPath)", "已添加 \(url.displayPath)"))
                self.narrow(toChosen: [(url, inside.hasSuffix("/") ? String(inside.dropLast()) : inside)])
                // The repositories inside it (#125), as for one on this Mac: they come a moment later, since the network
                // may be slow and the repository asked for is here already.
                self.lookInside([project])
            } catch {
                self.showSSHProblem(error.localizedDescription, detail: "", target: location.target)
            }
        }
    }

    /// Adds the repositories found inside a folder there, each in its own right, and keeps the folder as their group
    /// (#32), as a folder on this Mac is kept: in the main window, where a window of one folder is that group already.
    private func addSSHWorkspace(_ folder: URL, repositories: [URL], label: String) {
        if isMainWindow, !projectGroups.contains(folder.projectKey) { projectGroups.append(folder.projectKey) }
        listAgain(inside: folder.projectKey)
        var added = 0
        var landed: Project?
        var listed: [Project] = []
        for root in repositories {
            if let existing = projects.first(where: { $0.key == root.projectKey }) {
                existing.isDerived = false
                landed = landed ?? existing
                listed.append(existing)
                continue
            }
            let project = Project(url: root)
            addInstalled(project)
            listed.append(project)
            landed = landed ?? project
            added += 1
        }
        if let landed { select(landed) }
        persistProjects()
        lookInside(listed)
        showToast(added == 0 ? L("Already in the list", "已经在列表里了")
                             : L("Added \(added) repositories in \(label)", "已添加 \(label) 里的 \(added) 个仓库"))
    }

    /// Why a repository over SSH could not be added, in a dialog: the reason can be long, and may hold a command to copy.
    private func showSSHProblem(_ message: String, detail: String, target: SSHTarget? = nil) {
        var request = DialogRequest(style: .caution, symbol: "network.slash",
                                    title: L("Could not add the repository", "无法添加这个仓库"),
                                    confirmTitle: L("OK", "好"))
        request.message = message
        request.cancelTitle = nil
        if !detail.isEmpty { request.output = detail }
        if let target {
            // Connecting once in a terminal is how a new computer's key is checked and accepted.
            let command = "ssh " + target.arguments.map { $0.contains(" ") ? SSH.quote($0) : $0 }.joined(separator: " ")
            request.alternateTitle = L("Copy “\(command)”", "复制“\(command)”")
            request.onAlternate = { [weak self] in
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(command, forType: .string)
                self?.showToast(L("Copied", "已复制"))
            }
        }
        ask(request)
    }
}
