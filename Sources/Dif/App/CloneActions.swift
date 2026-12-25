import AppKit

/// A repository being cloned (#196): a line at the foot of the sidebar, until it is a project.
@MainActor @Observable final class CloneJob: Identifiable {
    nonisolated let id = UUID()
    nonisolated let address: String
    nonisolated let folder: URL
    var progress: Cloning.Progress?
    var isStopping = false
    @ObservationIgnored fileprivate var task: Task<Void, Never>?
    /// Entered until git is gone, and what a stopped clone left with it.
    @ObservationIgnored fileprivate let running = DispatchGroup()

    init(address: String, folder: URL) {
        self.address = address
        self.folder = folder
    }

    nonisolated var name: String { folder.lastPathComponent }

    /// How far it is, in words.
    var detail: String {
        if isStopping { return L("Stopping…", "正在停止…") }
        guard let progress else { return L("Connecting…", "正在连接…") }
        let percent = progress.percent.map { "\($0)%" } ?? ""
        switch progress.phase {
        case .preparing: return L("The server is getting ready…", "服务器正在准备…")
        case .receiving: return L("Downloading \(percent)", "下载 \(percent)") + (progress.amount.isEmpty ? "" : " · " + progress.amount)
        case .resolving: return L("Unpacking \(percent)", "解包 \(percent)")
        case .writing: return L("Writing files \(percent)", "写入文件 \(percent)")
        case .large: return L("Downloading large files \(percent)", "下载大文件 \(percent)")
        }
    }

    /// The bar's filled part: git counts each of its steps from 0 to 100, the download being most of the way.
    var fraction: Double {
        let part = Double(progress?.percent ?? 0) / 100
        switch progress?.phase {
        case nil, .preparing: return 0
        case .receiving: return 0.8 * part
        case .resolving: return 0.8 + 0.1 * part
        case .writing, .large: return 0.9 + 0.1 * part
        }
    }

    func stop() {
        isStopping = true
        task?.cancel()
    }
}

/// Clone Repository… (#196): an address and a folder, then git's own clone, with the user's keys, credential helper and
/// proxy as for a fetch. It goes on while other projects are worked in, and the repository joins the list at the end.
extension AppStore {
    static let cloneFolderKey = "cloneFolder"

    /// - Parameter address: typed already, where a repository was to be opened over SSH, or in a clone that failed.
    /// - Parameter folder: chosen already, in the latter.
    func presentClone(_ address: String = "", into folder: String? = nil) {
        let parent = cloneParent
        let place = { (address: String) -> String in
            let name = Cloning.folderName(of: Cloning.address(address))
            return name.isEmpty ? "" : (parent.appendingPathComponent(name).path as NSString).abbreviatingWithTildeInPath
        }
        var request = DialogRequest(style: .info, symbol: "arrow.down.circle", title: L("Clone Repository", "克隆仓库"),
                                    message: L("Git signs in as it does in a terminal: with your SSH keys, or the passwords your keychain keeps.",
                                               "和在终端里一样登录：用你的 SSH 密钥，或钥匙串里存的密码。"),
                                    confirmTitle: L("Clone", "克隆"))
        request.input = .init(placeholder: "https://github.com/owner/repo.git", text: address, label: L("Address", "地址"), problem: Cloning.problem)
        request.secondInput = .init(placeholder: L("Folder", "文件夹"), text: folder ?? place(address), label: L("Folder", "位置"),
                                    problem: { [weak self] path in
                                        let target = URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL
                                        if self?.clones.contains(where: { $0.folder == target }) == true {
                                            return L("Another repository is being cloned there", "正在往这里克隆另一个仓库")
                                        }
                                        return Self.worktreeFolderProblem(path)
                                    },
                                    follows: folder == nil ? place : nil,
                                    pickParent: L("Choose the folder the repository goes in", "选择仓库放在哪个文件夹里"))
        request.width = 520
        request.onAnswer = { [weak self] answer in
            self?.clone(Cloning.address(answer.text), into: URL(fileURLWithPath: (answer.secondText as NSString).expandingTildeInPath))
        }
        ask(request)
    }

    /// Where the last clone went, or else where the project on screen is.
    private var cloneParent: URL {
        var isDirectory: ObjCBool = false
        if let last = UserDefaults.standard.string(forKey: Self.cloneFolderKey), FileManager.default.fileExists(atPath: last, isDirectory: &isDirectory),
           isDirectory.boolValue { return URL(fileURLWithPath: last) }
        let main = currentProject.map { project in project.worktreeOf.flatMap { id in projects.first { $0.id == id } } ?? project }
        if let main, !main.isRemote { return main.url.deletingLastPathComponent() }
        return FileManager.default.homeDirectoryForCurrentUser
    }

    func clone(_ address: String, into chosen: URL) {
        let folder = chosen.standardizedFileURL
        UserDefaults.standard.set(folder.deletingLastPathComponent().path, forKey: Self.cloneFolderKey)
        let job = CloneJob(address: address, folder: folder)
        clones.append(job)
        if !sidebarVisible { showToast(L("Cloning \(job.name)…", "正在克隆 \(job.name)…")) }
        let running = job.running
        running.enter()
        job.task = Task.detached { [weak self] in
            var problem: Error?
            do {
                try await Git.clone(address, into: folder) { progress in
                    Task { @MainActor in if job.progress != progress { job.progress = progress } }
                }
            } catch { problem = error }
            running.leave()
            await self?.cloneEnded(job, problem)
        }
    }

    private func cloneEnded(_ job: CloneJob, _ problem: Error?) {
        clones.removeAll { $0.id == job.id }
        if problem is CancellationError { return }
        if let problem, !Cloning.leftRepository(problem.localizedDescription) {
            var request = DialogRequest(style: .caution, symbol: "exclamationmark.triangle", title: L("Could not clone \(job.name)", "无法克隆 \(job.name)"),
                                        message: remoteNote(problem) ?? "", output: problem.localizedDescription,
                                        confirmTitle: L("Try Again…", "重试…"))
            request.onConfirm = { [weak self] in
                self?.presentClone(job.address, into: (job.folder.path as NSString).abbreviatingWithTildeInPath)
            }
            return ask(request)
        }
        // Someone at work elsewhere is not taken away from it.
        let stays = currentProject != nil
        addProjects([job.folder], selecting: !stays)
        if let problem {
            showFailure(L("Cloned \(job.name), but not all of its files could be written", "\(job.name) 已克隆，但有文件没能写入"), problem)
        } else if stays {
            showToast(L("Cloned \(job.name)", "已克隆 \(job.name)"), action: ToastAction(title: L("Open", "打开")) { [weak self] in self?.showCloned(job.folder) })
        } else {
            showToast(L("Cloned \(job.name)", "已克隆 \(job.name)"))
        }
    }

    private func showCloned(_ folder: URL) {
        let path = folder.resolvingSymlinksInPath().path
        if let project = projects.first(where: { !$0.isRemote && $0.url.resolvingSymlinksInPath().path == path }) { return select(project) }
        addProjects([folder])
    }

    /// The window goes: nothing half cloned stays behind. Git takes a moment to end.
    func stopClones() {
        clones.forEach { $0.stop() }
        let end = DispatchTime.now() + 3
        clones.forEach { _ = $0.running.wait(timeout: end) }
    }

    static var stoppingClones: String { L("What has arrived so far is deleted.", "已经下载的部分会被删掉。") }

    /// Named in the question before that, among the programs still running in terminals.
    var cloneItems: [DialogRequest.Item] {
        clones.map { DialogRequest.Item(title: $0.name, detail: L("Cloning", "正在克隆"), symbol: "arrow.down.circle") }
    }
}
