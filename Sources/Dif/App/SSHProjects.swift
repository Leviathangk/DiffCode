import AppKit

/// Adding a repository on another computer (#13): typed as `me@server:/srv/app`, reached with the system's ssh and the
/// user's keys, then listed like any other project.
extension AppStore {
    static let lastSSHLocationKey = "lastSSHLocation"

    func presentAddSSHProject() {
        var request = DialogRequest(style: .info, symbol: "network",
                                    title: L("Add a Repository over SSH", "通过 SSH 添加仓库"),
                                    confirmTitle: L("Add", "添加"))
        request.message = L("The computer and the folder, as for scp: me@server:/srv/app. A port goes in an address: ssh://me@server:2222/srv/app. \(appName) logs in with your SSH keys and agent and ~/.ssh/config.",
                            "电脑和文件夹，写法和 scp 一样：me@server:/srv/app。带端口时写成 ssh://me@server:2222/srv/app。\(appName) 用你的 SSH 密钥、agent 和 ~/.ssh/config 登录。")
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
                let reply = try await SSH.run("[ -d \(folder) ] || exit 3; cd -- \(folder) 2>/dev/null || exit 4; git rev-parse --show-toplevel", on: location.target)
                let top = String(decoding: reply.output, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                guard reply.status == 0, top.hasPrefix("/") else {
                    let said = reply.errorText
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
                    self.select(existing)
                    self.showToast(L("Already in the list", "已经在列表里了"))
                    return
                }
                let project = Project(url: url)
                self.addInstalled(project)
                self.select(project)
                self.persistProjects()
                self.showToast(L("Added \(url.displayPath)", "已添加 \(url.displayPath)"))
            } catch {
                self.showSSHProblem(error.localizedDescription, detail: "", target: location.target)
            }
        }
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
