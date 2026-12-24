import AppKit
import CryptoKit
import ImageIO
import UniformTypeIdentifiers

/// Icons the user gives projects in DiffCode (#183), in place of the one recognised in them (`ProjectIcon`). A small
/// copy of the picture is kept with DiffCode's own files, in one named for the project's folder: nothing is written
/// into the project, each work tree of a repository can have its own, and the picture it was made from may go.
enum OwnIcon {
    /// The longest side of the copy that is kept: more than an icon is drawn at.
    static let keptPixels = 256
    /// A larger file is no picture for an icon: something else was picked.
    static let largest = 64 << 20

    struct NotAPicture: LocalizedError, Equatable {
        let name: String
        var errorDescription: String? {
            L("“\(name)” isn't a picture \(appName) can read. PNG, SVG, ICO and JPEG all work.",
              "“\(name)”不是 \(appName) 能读的图片。PNG、SVG、ICO、JPEG 都可以用。")
        }
    }

    static let folder: URL = {
        #if DEBUG || DIF_HOOKS
        // Tests and test windows keep theirs away from the real ones.
        if let folder = ProcessInfo.processInfo.environment["DIF_ICONS_DIR"] { return URL(fileURLWithPath: folder, isDirectory: true) }
        if NSClassFromString("XCTestCase") != nil {
            return FileManager.default.temporaryDirectory.appendingPathComponent("DiffCode-test-icons", isDirectory: true)
        }
        #endif
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return support.appendingPathComponent("DiffCode/Icons", isDirectory: true)
    }()

    /// Where the project with this key has its own icon, whether or not there is one.
    static func file(for key: String) -> URL {
        let name = SHA256.hash(data: Data(key.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
        return folder.appendingPathComponent(name + ".png")
    }

    /// A picture file's image at most `pixels` on a side; nil when it is none, or cannot be read.
    static func read(_ file: URL, pixels: Int) -> CGImage? {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? handle.close() }
        guard let head = try? handle.read(upToCount: 4096) else { return nil }
        let kind = ProjectIcon.describe([UInt8](head))?.0
        // Any kind the system reads will do, not only those looked for in a project; only an SVG is read its own way.
        return ProjectIcon.thumbnail(of: file, kind: kind ?? .png, pixels: pixels)
    }

    /// Keeps a small copy of the picture in `source` as `file`.
    static func keep(_ source: URL, as file: URL) throws {
        let length = try source.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        guard length <= largest, let image = read(source, pixels: keptPixels), let picture = png(image) else {
            throw NotAPicture(name: source.lastPathComponent)
        }
        try write(picture, to: file)
    }

    /// Writes an icon's file whole: a reader finds the old picture or the new one.
    static func write(_ picture: Data, to file: URL) throws {
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try picture.write(to: file, options: .atomic)
    }

    private static func png(_ image: CGImage) -> Data? {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        return CGImageDestinationFinalize(destination) ? data as Data : nil
    }
}

extension AppStore {
    /// Asks for the picture that is to stand for the project, starting in its folder: it often has a better one than the
    /// one that was recognised.
    func askProjectIcon(_ project: Project) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.image]
        panel.prompt = L("Choose", "选择")
        panel.message = L("Choose a picture for “\(project.name)”.", "为“\(project.name)”选一张图片。")
        if !project.isRemote, !project.needsAccess { panel.directoryURL = project.url }
        let done: (NSApplication.ModalResponse) -> Void = { [weak self, weak project] response in
            if response == .OK, let picture = panel.url, let project { self?.setIcon(from: picture, of: project) }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: done) } else { done(panel.runModal()) }
    }

    /// Gives the project an icon of its own in DiffCode, kept across launches.
    func setIcon(from picture: URL, of project: Project) {
        let file = project.ownIconFile
        Task { @MainActor [weak self, weak project] in
            let failure = await Task.detached(priority: .userInitiated) { () -> Error? in
                do { try OwnIcon.keep(picture, as: file) } catch { return error }
                return nil
            }.value
            if let failure {
                self?.showFailure(L("Couldn't change the icon", "无法更换图标"), failure)
            } else {
                project?.lookForIcon(again: true)
            }
        }
    }

    /// Back to the icon recognised in the project, or its letter.
    func restoreIcon(of project: Project) {
        try? FileManager.default.removeItem(at: project.ownIconFile)
        project.lookForIcon(again: true)
    }

    /// The icons the user gave these projects, for an Undo that brings them back.
    func ownIcons(of projects: [Project]) -> [URL: Data] {
        let files = projects.filter(\.hasOwnIcon).map(\.ownIconFile)
        return Dictionary(files.compactMap { file in (try? Data(contentsOf: file)).map { (file, $0) } }, uniquingKeysWith: { first, _ in first })
    }

    /// Icons back where `ownIcons` read them, unless there are others by now.
    func restoreOwnIcons(_ icons: [URL: Data]) {
        for (file, picture) in icons where !FileManager.default.fileExists(atPath: file.path) {
            try? OwnIcon.write(picture, to: file)
        }
    }

    /// Find Action's Change Project Icon…: the project on screen.
    func changeCurrentProjectIcon() {
        guard let project = currentProject else { return }
        askProjectIcon(project)
    }
}
