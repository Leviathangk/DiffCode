import XCTest
@testable import DifKit

/// ⌘C in the file tree: what lands on the pasteboard, and what the toast says about it.
final class CopyFilesTests: XCTestCase {
    @MainActor
    private func project(for folder: URL) -> Project {
        Project(url: folder)
    }

    /// Two paths, the first of them gone: only the file that is there is copied, and the toast names that one rather
    /// than the missing one.
    @MainActor
    func testACopiedFileIsNamedNotTheMissingOne() throws {
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("DifCopy-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        try "kept\n".write(to: folder.appendingPathComponent("kept.txt"), atomically: true, encoding: .utf8)

        let store = AppStore()
        let board = NSPasteboard(name: NSPasteboard.Name("DifTests-copy-" + UUID().uuidString))
        defer { board.releaseGlobally() }
        let copied = store.copyFiles(["gone.txt", "kept.txt"], in: project(for: folder), to: board)

        XCTAssertEqual(copied.map(\.lastPathComponent), ["kept.txt"])
        let urls = (board.readObjects(forClasses: [NSURL.self], options: nil) as? [URL]) ?? []
        XCTAssertEqual(urls.map(\.lastPathComponent), ["kept.txt"])
        XCTAssertEqual(store.toast, L("Copied kept.txt", "已复制 kept.txt"))
    }

    /// Nothing on disk: nothing is copied, and the toast says so.
    @MainActor
    func testNothingThatIsGoneIsCopied() throws {
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("DifCopy-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let store = AppStore()
        let board = NSPasteboard(name: NSPasteboard.Name("DifTests-copy-" + UUID().uuidString))
        defer { board.releaseGlobally() }
        let copied = store.copyFiles(["gone.txt"], in: project(for: folder), to: board)
        XCTAssertTrue(copied.isEmpty)
        XCTAssertEqual(store.toast, L("Nothing to copy: these files are gone", "没有可复制的：这些文件已经不在了"))
    }
}
