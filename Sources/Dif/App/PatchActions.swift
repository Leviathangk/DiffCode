import AppKit
import UniformTypeIdentifiers

/// "Create Patch…" and "Copy as Patch" (#141): picked commits, or the local changes to picked files, as one patch file
/// that git on any computer applies.
extension AppStore {
    /// What a patch is made of.
    enum PatchSource {
        /// Commits, newest first, as the lists run.
        case commits([Commit])
        /// What the working tree changes in these files, against HEAD.
        case changes([FileChange])

        /// How many commits or files can be in it: not merges, nor files with conflicts. A file with a staged and an
        /// unstaged half (#35) is one.
        var count: Int {
            switch self {
            case .commits(let commits): return commits.filter { !$0.isMerge }.count
            case .changes(let changes): return Set(changes.filter(PatchFile.takes).map(\.path)).count
            }
        }
    }

    /// The two items, for a commit's right-click menu, greyed out for merges alone; and for a file's or folder's in the
    /// Changes list, which has none when there is nothing to put in.
    func addPatchItems(to menu: NSMenu, _ source: PatchSource, in project: Project) {
        let count = source.count
        let title: String
        switch source {
        case .commits:
            title = count > 1 ? L("Create Patch from \(count) Commits…", "为 \(count) 个提交创建补丁…") : L("Create Patch…", "创建补丁…")
        case .changes:
            title = count > 1 ? L("Create Patch from \(count) Files…", "为 \(count) 个文件创建补丁…") : L("Create Patch…", "创建补丁…")
        }
        let create = ClosureMenuItem(title) { [weak self] in self?.presentPatch(source, in: project) }
        let copy = ClosureMenuItem(L("Copy as Patch", "复制为补丁")) { [weak self] in self?.copyPatch(source, in: project) }
        for item in [create, copy] {
            if count == 0 {
                item.isEnabled = false
                // The menu asks again as it opens.
                item.enabledWhen = { false }
            }
            menu.addItem(item)
        }
    }

    /// A commit's patch is named after it; several commits', and local changes', after the project.
    func patchName(_ source: PatchSource, in project: Project) -> String {
        switch source {
        case .commits(let commits) where source.count == 1:
            return PatchFile.fileName(commits.first { !$0.isMerge }?.subject ?? project.name)
        case .commits: return PatchFile.fileName("\(project.name) \(source.count) commits")
        case .changes: return PatchFile.fileName(project.name)
        }
    }

    func presentPatch(_ source: PatchSource, in project: Project) {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "patch") ?? .plainText]
        // A name ending in .diff is as good.
        panel.allowsOtherFileTypes = true
        panel.canCreateDirectories = true
        panel.isExtensionHidden = false
        panel.nameFieldStringValue = patchName(source, in: project)
        panel.prompt = L("Create", "创建")
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            if response == .OK, let url = panel.url { self?.writePatch(source, to: url, in: project) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    /// Writes the patch on this computer, wherever the repository is, byte for byte as git gives it.
    func writePatch(_ source: PatchSource, to url: URL, in project: Project) {
        makePatch(source, in: project) { [weak self] data, leftOut in
            guard let self else { return }
            do {
                try data.write(to: url, options: .atomic)
                self.showToast(L("Created \(url.lastPathComponent)", "已创建 \(url.lastPathComponent)") + Self.leftOutNote(leftOut),
                               action: ToastAction(title: L("Reveal in Finder", "在 Finder 中显示")) {
                                   NSWorkspace.shared.activateFileViewerSelecting([url])
                               })
            } catch {
                self.showFailure(L("Could not create \(url.lastPathComponent)", "无法创建 \(url.lastPathComponent)"), error)
            }
        }
    }

    func copyPatch(_ source: PatchSource, in project: Project, to pasteboard: NSPasteboard = .general) {
        makePatch(source, in: project) { [weak self] data, leftOut in
            pasteboard.clearContents()
            pasteboard.setString(TextCodec.decode(data), forType: .string)
            // Text is all a clipboard holds: files in another encoding apply from a file only.
            let encoding = String(data: data, encoding: .utf8) == nil
                ? L(" · not all of it is UTF-8: to apply it, use Create Patch…", " · 其中有非 UTF-8 的内容，要应用请用“创建补丁…”") : ""
            self?.showToast(L("Copied the patch", "已复制补丁") + Self.leftOutNote(leftOut) + encoding)
        }
    }

    /// The commits that are not in a patch, for the toast after it.
    private static func leftOutNote(_ count: Int) -> String {
        guard count > 0 else { return "" }
        return count == 1 ? L(" · 1 commit has no patch (a merge, or empty)", " · 有 1 个提交没有补丁（合并或空提交）")
                          : L(" · \(count) commits have no patch (merges, or empty)", " · 有 \(count) 个提交没有补丁（合并或空提交）")
    }

    /// Puts the patch together and hands it on with the number of commits left out; says so when there is nothing in it.
    private func makePatch(_ source: PatchSource, in project: Project, _ done: @escaping @MainActor (Data, Int) -> Void) {
        // What was typed in the viewer goes to disk first: the patch has the files as they are there.
        if case .changes = source, !viewer.saveEdits() { return }
        runActivity(L("Creating the patch…", "正在创建补丁…"), in: project) { [weak self] in
            do {
                let data: Data
                var leftOut = 0
                switch source {
                case .commits(let commits):
                    let made = try await PatchFile.commits(commits.map(\.hash), in: project.url)
                    (data, leftOut) = (made.data, made.leftOut)
                case .changes(let changes):
                    data = try await PatchFile.changes(changes, in: project.url)
                }
                if data.isEmpty {
                    self?.showToast(L("Nothing in it to put in a patch", "没有可以写进补丁的改动"))
                } else {
                    done(data, leftOut)
                }
            } catch {
                self?.showFailure(L("Could not create the patch", "无法创建补丁"), error)
            }
        }
    }
}
