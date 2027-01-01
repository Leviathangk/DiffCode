import Foundation

/// Add by Path… (#227): many projects at once from a list, one folder to a line, as another program keeps them. What
/// could not be added comes back in the same field, with the reason.
extension AppStore {
    /// What became of the folders of a list.
    struct AddedPaths {
        /// The repositories that were not in the list of projects before.
        var added = 0
        /// The folders that are not there, those without a repository, and those git would not open.
        var missing: [URL] = []
        var empty: [URL] = []
        var refused: [URL] = []
        /// Git's reason for the first of these.
        var refusal: Git.Refusal?
    }

    func presentAddPaths() {
        askForPaths("", message: L("One folder to a line: repositories, or folders holding several.",
                                   "一行一个文件夹：可以是仓库，也可以是装着几个仓库的文件夹。"),
                    cancel: L("Cancel", "取消"))
    }

    private func askForPaths(_ text: String, message: String, output: String? = nil, cancel: String) {
        var request = DialogRequest(style: .info, symbol: "list.bullet.rectangle", title: L("Add by Path", "按路径添加"),
                                    message: message, output: output, confirmTitle: L("Add", "添加"), cancelTitle: cancel)
        request.input = .init(placeholder: "~/code/shop-app", text: text, lines: 10, problem: { PathList.parse($0).isEmpty ? "" : nil })
        request.width = 560
        request.onSubmit = { [weak self] in self?.addListed($0) }
        ask(request)
    }

    /// Adds the folders named in `text`, one to a line.
    func addListed(_ text: String) {
        let lines = PathList.parse(text)
        let urls = lines.compactMap(\.url)
        if urls.count > 1 { showToast(L("Adding \(urls.count) folders…", "正在添加 \(urls.count) 个文件夹…")) }
        addProjects(urls) { [weak self] in self?.listedAdded(lines, $0) }
    }

    private func listedAdded(_ lines: [PathList.Line], _ outcome: AddedPaths) {
        // By reason, so that the lines stand in the order the reasons are told in.
        let among = { (urls: [URL]) in lines.filter { line in line.url.map(urls.contains) ?? false }.map(\.text) }
        let gone = among(outcome.missing) + lines.filter { $0.url == nil }.map(\.text)
        let empty = among(outcome.empty), refused = among(outcome.refused)
        let left = gone + empty + refused
        let done: String? = switch outcome.added {
        case 0: nil
        case 1: L("Added 1 repository", "已添加 1 个仓库")
        default: L("Added \(outcome.added) repositories", "已添加 \(outcome.added) 个仓库")
        }
        guard !left.isEmpty else { return showToast(done ?? L("Already in the list", "已经在列表里了")) }
        var reasons: [String] = []
        if !gone.isEmpty { reasons.append(L("no such folder (\(gone.count))", "找不到文件夹（\(gone.count) 个）")) }
        if !empty.isEmpty { reasons.append(L("no Git repository in it (\(empty.count))", "里面没有 Git 仓库（\(empty.count) 个）")) }
        if !refused.isEmpty { reasons.append(L("Git won't open it (\(refused.count))", "Git 拒绝打开（\(refused.count) 个）")) }
        let why = reasons.joined(separator: L(", ", "、"))
        let message = (done.map { $0 + L(". ", "。") } ?? "") + L("These were not added: \(why).", "下面这些没有添加：\(why)。")
        let output = outcome.refusal.map { [$0.message, $0.trustCommand].compactMap { $0 }.joined(separator: "\n") }
        let show = { [weak self] in
            guard let self else { return }
            self.askForPaths(left.joined(separator: "\n"), message: message, output: output, cancel: L("Close", "关闭"))
        }
        // Another question may be on screen by now: it is not taken away.
        if popup == .dialog, dialog != nil {
            showToast(L("Paths not added: \(left.count)", "有 \(left.count) 个路径没有添加"), action: ToastAction(title: L("Show", "查看"), handler: show))
        } else {
            // "Adding…" is over.
            dismissToast()
            show()
        }
    }
}
