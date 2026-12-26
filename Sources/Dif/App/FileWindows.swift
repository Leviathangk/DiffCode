import AppKit

/// A file in a window of its own: dropped on DiffCode, opened with it in Finder, or named after `diffcode` in a terminal.
/// The window shows that file and nothing else, and the main window and its project list stay as they are.
struct SingleFile: Equatable {
    let url: URL
    /// The folder above it that is a repository's, when it is in one: its changes and its history are to be had there.
    let repository: URL?
    /// What tells this window from another file's: where the file is, whatever link or spelling led there.
    let identity: String

    init(_ url: URL) {
        self.url = url.standardizedFileURL
        repository = Self.repository(above: self.url)
        // A link's canonical path is the link's own, so it is followed first.
        let real = self.url.resolvingSymlinksInPath()
        identity = (try? real.resourceValues(forKeys: [.canonicalPathKey]))?.canonicalPath ?? real.path
    }

    /// The nearest folder above `file` with a `.git` in it: a folder, or the file a work tree and a submodule have. Only looked
    /// at, neither listed nor handed to git: for that macOS would ask the user first in Documents, Downloads and the like, when
    /// all they asked for is to read one file.
    static func repository(above file: URL) -> URL? {
        guard !file.pathComponents.contains(".git") else { return nil }
        var folder = file.deletingLastPathComponent()
        while folder.path != "/" {
            if FileManager.default.fileExists(atPath: folder.appendingPathComponent(".git").path) { return folder }
            folder = folder.deletingLastPathComponent()
        }
        return nil
    }

    /// What the viewer shows: the file as it is, whatever git has of it. In a repository its path counts from there, as a
    /// picture or a link that begins with `/` does.
    var request: DiffRequest {
        let root = repository ?? url.deletingLastPathComponent()
        return DiffRequest(root: root, path: String(url.path.dropFirst(root.path == "/" ? 1 : root.path.count + 1)), oldPath: nil, kind: nil, source: .file)
    }

    /// The window's title, for the Window menu and Mission Control: there is a README.md in many a folder.
    var title: String { url.lastPathComponent + " — " + url.deletingLastPathComponent().lastPathComponent }

    /// How many files given at once open: each has a window.
    static let mostAtOnce = 10
}

/// What DiffCode was given at once: dropped on a window or on the Dock icon, opened with it in Finder, or named after `dif` in
/// a terminal. What is not there is left out.
struct GivenItems: Equatable {
    /// Their repositories join the list of the window they were given to.
    var folders: [URL] = []
    /// Each opens in a window of its own.
    var files: [URL] = []
    /// Two files and nothing else: they are compared, in this order.
    var compared: [URL] = []

    init(_ urls: [URL]) {
        if let pair = ComparedFiles.openedTogether(urls) {
            compared = pair
            return
        }
        for url in urls {
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) else { continue }
            if isDirectory.boolValue { folders.append(url) } else { files.append(url) }
        }
    }

    var isEmpty: Bool { folders.isEmpty && files.isEmpty && compared.isEmpty }
}

/// How large a file's window opens, and where.
enum FileWindowPlace {
    static let usual = NSSize(width: 960, height: 820)
    private static let key = "fileWindowSize"

    /// As large as the last one was made by hand.
    static var size: NSSize {
        guard let kept = UserDefaults.standard.string(forKey: key) else { return usual }
        let size = NSSizeFromString(kept)
        return size.width > 0 && size.height > 0 ? size : usual
    }

    static func keep(_ size: NSSize) { UserDefaults.standard.set(NSStringFromSize(size), forKey: key) }

    /// `frame` moved, and made smaller if need be, to be on screen as a whole.
    static func fitted(_ frame: NSRect, in visible: NSRect) -> NSRect {
        var fitted = frame
        fitted.size.width = min(frame.width, visible.width)
        fitted.size.height = min(frame.height, visible.height)
        fitted.origin.x = min(max(frame.minX, visible.minX), visible.maxX - fitted.width)
        // The top edge is what stays where it was asked for.
        fitted.origin.y = min(max(frame.maxY - fitted.height, visible.minY), visible.maxY - fitted.height)
        return fitted
    }
}

/// The window of one file, as far as it is not the viewer's.
extension AppStore {
    static let showInProjectCommand = "file.showInProject"

    /// The commands that do something there; the rest are for projects.
    static let singleFileCommands: Set<String> = [
        "file.compareText", "file.compareFiles", "file.compareFolders", "git.refresh", "file.save", "file.exportHTML", "file.exportPDF",
        "file.reveal", "file.openInEditor", "file.copyWholePath", "file.copyPath", "file.copyReference", "view.closeFile",
        "view.foldBlock", "view.unfoldBlock", "view.foldAll", "view.unfoldAll", "view.wrap", "view.minimap", "view.markdown",
        "view.fontUp", "view.fontDown", "view.uiFontUp", "view.uiFontDown", "view.theme", "nav.action", "nav.line", "nav.outline",
    ]

    /// Whether the window's file has a project to be looked at in.
    var canShowInProject: Bool { singleFile?.repository != nil }

    /// The file, read again whenever another program writes it.
    func openSingleFile(_ file: SingleFile) {
        leaveViewerAlone()
        viewer.onOpenLinkedFile = { [weak self] in self?.openLinkedFile($0) }
        viewer.openStandalone(file.request)
        singleFileWatcher = FileWatcher(root: URL(fileURLWithPath: file.identity), isFile: true) { [weak self] _ in
            Task { @MainActor in self?.singleFileChanged() }
        }
    }

    /// The file was written, by another program or from here. While it is replaced it may be gone for a moment, so it is looked
    /// for once more before the window says that it is.
    private func singleFileChanged(again: Bool = false) {
        guard let singleFile, singleFileWatcher != nil else { return }
        if viewer.isLoading || (!again && !FileManager.default.fileExists(atPath: singleFile.url.path)) {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in self?.singleFileChanged(again: true) }
            return
        }
        viewer.reloadIfStale(base: nil)
    }

    /// Back in this window, should nothing have told of a change.
    func readSingleFileAgain() {
        if singleFile != nil { viewer.reloadIfStale(base: nil) }
    }

    /// A link of the Markdown file leads to another file: that one opens as this one did. A folder shows in Finder.
    private func openLinkedFile(_ url: URL) {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) else {
            return showToast(L("There is no \(url.lastPathComponent)", "没有找到 \(url.lastPathComponent)"))
        }
        if isDirectory.boolValue {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        } else {
            (NSApp.delegate as? AppDelegate)?.openFileWindow(url)
        }
    }

    /// The file in its repository, in the main window: its changes, its history and who wrote what are there.
    func showInProject() {
        guard let singleFile, canShowInProject, viewer.saveEdits() else { return }
        (NSApp.delegate as? AppDelegate)?.showInProject(singleFile.url)
    }

    /// Files and folders dropped on this window.
    func takeDropped(_ urls: [URL]) {
        (NSApp.delegate as? AppDelegate)?.open(GivenItems(urls), givenTo: self)
    }

    static var showInProjectTitle: String { L("Show in Project", "在项目中查看") }
}
