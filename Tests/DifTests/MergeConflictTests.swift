import XCTest
@testable import DifKit

/// Conflict markers in a file that git takes for resolved, because it was `git add`ed with them (D#156): until the merge
/// is done they get their buttons all the same. The same cases as in `viewer.rs`.
final class MergeConflictTests: XCTestCase {
    private var root: URL!
    private let story = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n"

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-conflict-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "merge.conflictStyle", "merge")
        try git("config", "core.autocrlf", "false")
        func commit(_ text: String, _ message: String) throws {
            try text.write(to: root.appendingPathComponent("story.txt"), atomically: true, encoding: .utf8)
            try git("add", "-A")
            try git("commit", "-q", "-m", message)
        }
        try commit(story, "Start")
        try git("checkout", "-q", "-b", "other")
        try commit(story.replacingOccurrences(of: "two", with: "two of theirs").replacingOccurrences(of: "eight", with: "eight of theirs"), "Theirs")
        try git("checkout", "-q", "main")
        try commit(story.replacingOccurrences(of: "two", with: "two of ours").replacingOccurrences(of: "eight", with: "eight of ours"), "Ours")
        try git("merge", "-q", "other")
    }

    override func tearDown() { try? FileManager.default.removeItem(at: root) }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        // A merge that stops at a conflict says so with its status.
        XCTAssertEqual(process.terminationStatus, arguments == ["merge", "-q", "other"] ? 1 : 0, "git \(arguments.joined(separator: " "))")
    }

    @MainActor private func open(staging: Bool = false) -> (AppStore, Project, CodeScrollContainer) {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: 900, height: 400))
        store.viewer.attach(container)
        store.addInstalled(project)
        project.usesStagingArea = staging
        store.select(project)
        addTeardownBlock { @MainActor in project.stopWatching(); store.closeDown() }
        return (store, project, container)
    }

    /// Reads the repository and shows its file, until `condition` holds.
    @MainActor private func settle(_ store: AppStore, _ project: Project, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<500 {
            if project.hasLoaded, !project.isRefreshing, !store.isApplyingEdit {
                store.syncViewer()
                if !store.viewer.isLoading, store.viewer.document != nil, condition() { return }
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        let viewer = store.viewer
        XCTFail("timed out: \(String(describing: viewer.request?.kind)) \(viewer.conflictCount) \(viewer.document?.right.lines ?? [])", line: line)
    }

    @MainActor func testAFileAddedWithItsMarkersKeepsTheButtons() async throws {
        try git("add", "story.txt")
        try git("reset", "-q", "--", "story.txt")
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settle(store, project) { viewer.conflictCount == 2 }
        XCTAssertEqual(viewer.request?.kind, .modified, "resolved, as far as git knows")
        XCTAssertTrue(viewer.showsConflicts)
        XCTAssertFalse(viewer.showsStagedConflicts)
        XCTAssertEqual(container.canvas.conflicts.count, 2)
        XCTAssertFalse(viewer.canRevertHunks, "a conflict's buttons take the place of the change's arrow")

        viewer.resolveConflict(0, choice: .theirs)
        XCTAssertEqual(viewer.conflictCount, 1)
        XCTAssertTrue(viewer.showsConflicts)
        viewer.resolveConflict(0, choice: .both)
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertFalse(viewer.showsConflicts, "nothing left to say")
        XCTAssertEqual(try String(contentsOf: root.appendingPathComponent("story.txt"), encoding: .utf8),
                       "one\ntwo of theirs\nthree\nfour\nfive\nsix\nseven\neight of ours\neight of theirs\nnine\n")
        try await settle(store, project) { viewer.canRevertHunks && container.canvas.showsRevertButtons }

        // Taken back in the editor, the last one is there again.
        container.canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 1)
        XCTAssertFalse(container.canvas.showsRevertButtons)
    }

    @MainActor func testWithoutAMergeMarkersAreText() async throws {
        try git("add", "story.txt")
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settle(store, project) { viewer.showsConflicts }
        // The merge ends with the file on screen, its markers still in it.
        try git("merge", "--quit")
        project.refresh()
        try await settle(store, project) { !viewer.isMerging }
        XCTAssertFalse(viewer.showsConflicts)
        XCTAssertTrue(container.canvas.conflicts.isEmpty)
        XCTAssertTrue(viewer.canRevertHunks)
    }

    /// With the staging area (#35) the staged half cannot be typed in: it says so, and leads to the one that can.
    @MainActor func testAStagedOneIsUnstagedToResolve() async throws {
        try git("add", "story.txt")
        let (store, project, container) = open(staging: true)
        let viewer = store.viewer
        try await settle(store, project) { viewer.request?.isStaged == true && viewer.conflictCount == 2 }
        XCTAssertTrue(viewer.showsStagedConflicts)
        XCTAssertFalse(viewer.showsConflicts)
        XCTAssertTrue(container.canvas.conflicts.isEmpty, "no buttons where nothing can be changed")
        store.unstageToResolve("story.txt", in: project)
        try await settle(store, project) { viewer.showsConflicts }
        XCTAssertEqual(viewer.request?.path, "story.txt")
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertFalse(viewer.showsStagedConflicts)
        XCTAssertEqual(project.changes.map(\.stage), [.unstaged])
    }

    /// One git still holds as a conflict is as it was: also with none of its markers left.
    @MainActor func testAConflictStaysOneUntilItIsMarkedAsResolved() async throws {
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settle(store, project) { viewer.conflictCount == 2 }
        XCTAssertEqual(viewer.request?.kind, .conflicted)
        XCTAssertEqual(container.canvas.conflicts.count, 2)
        viewer.resolveConflict(0, choice: .ours)
        viewer.resolveConflict(0, choice: .ours)
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertTrue(viewer.showsConflicts, "Mark as Resolved is still to be clicked")
    }
}
