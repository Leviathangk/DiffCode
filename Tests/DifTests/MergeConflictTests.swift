import XCTest
@testable import DifKit

/// DiffCode with the repository in `root`, and what shows its files.
@MainActor func openMerge(_ root: URL, staging: Bool = false, width: CGFloat = 900, for test: XCTestCase) -> (AppStore, Project, CodeScrollContainer) {
    let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
    let project = Project(url: root)
    let container = CodeScrollContainer(frame: NSRect(x: 0, y: 0, width: width, height: 400))
    store.viewer.attach(container)
    store.addInstalled(project)
    project.usesStagingArea = staging
    store.select(project)
    test.addTeardownBlock { @MainActor in project.stopWatching(); store.closeDown() }
    return (store, project, container)
}

/// Reads the repository and shows its file, until `condition` holds.
@MainActor func settleMerge(_ store: AppStore, _ project: Project, line: UInt = #line, _ condition: () -> Bool) async throws {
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
        process.waitToEnd()
        // A merge that stops at a conflict says so with its status.
        XCTAssertEqual(process.terminationStatus, arguments == ["merge", "-q", "other"] ? 1 : 0, "git \(arguments.joined(separator: " "))")
    }

    @MainActor private func open(staging: Bool = false) -> (AppStore, Project, CodeScrollContainer) {
        openMerge(root, staging: staging, for: self)
    }

    @MainActor func testAFileAddedWithItsMarkersKeepsTheButtons() async throws {
        try git("add", "story.txt")
        try git("reset", "-q", "--", "story.txt")
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settleMerge(store, project) { viewer.conflictCount == 2 }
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
        try await settleMerge(store, project) { viewer.canRevertHunks && container.canvas.showsRevertButtons }

        // Taken back in the editor, the last one is there again.
        container.canvas.undoTyping()
        XCTAssertEqual(viewer.conflictCount, 1)
        XCTAssertFalse(container.canvas.showsRevertButtons)
    }

    @MainActor func testWithoutAMergeMarkersAreText() async throws {
        try git("add", "story.txt")
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settleMerge(store, project) { viewer.showsConflicts }
        // The merge ends with the file on screen, its markers still in it.
        try git("merge", "--quit")
        project.refresh()
        try await settleMerge(store, project) { !viewer.isMerging }
        XCTAssertFalse(viewer.showsConflicts)
        XCTAssertTrue(container.canvas.conflicts.isEmpty)
        XCTAssertTrue(viewer.canRevertHunks)
    }

    /// With the staging area (#35) the staged half cannot be typed in: it says so, and leads to the one that can.
    @MainActor func testAStagedOneIsUnstagedToResolve() async throws {
        try git("add", "story.txt")
        let (store, project, container) = open(staging: true)
        let viewer = store.viewer
        try await settleMerge(store, project) { viewer.request?.isStaged == true && viewer.conflictCount == 2 }
        XCTAssertTrue(viewer.showsStagedConflicts)
        XCTAssertFalse(viewer.showsConflicts)
        XCTAssertTrue(container.canvas.conflicts.isEmpty, "no buttons where nothing can be changed")
        store.unstageToResolve("story.txt", in: project)
        try await settleMerge(store, project) { viewer.showsConflicts }
        XCTAssertEqual(viewer.request?.path, "story.txt")
        XCTAssertEqual(viewer.conflictCount, 2)
        XCTAssertFalse(viewer.showsStagedConflicts)
        XCTAssertEqual(project.changes.map(\.stage), [.unstaged])
    }

    /// One git still holds as a conflict is as it was: also with none of its markers left.
    @MainActor func testAConflictStaysOneUntilItIsMarkedAsResolved() async throws {
        let three = Settings.shared.threePaneMerge
        Settings.shared.threePaneMerge = false
        defer { Settings.shared.threePaneMerge = three }
        let (store, project, container) = open()
        let viewer = store.viewer
        try await settleMerge(store, project) { viewer.conflictCount == 2 }
        XCTAssertEqual(viewer.request?.kind, .conflicted)
        XCTAssertEqual(container.canvas.conflicts.count, 2)
        viewer.resolveConflict(0, choice: .ours)
        viewer.resolveConflict(0, choice: .ours)
        XCTAssertEqual(viewer.conflictCount, 0)
        XCTAssertTrue(viewer.showsConflicts, "Mark as Resolved is still to be clicked")
    }
}

/// Taking one side of a conflict whole, also once the file was added, until the merge is done (D#156). The same cases as
/// in `remote.rs` and `branch_actions.rs`.
final class ConflictSideTests: XCTestCase {
    /// The files both sides of a merge changed, with the sides that still have them. A name can hold what git's own lists
    /// are put together with.
    private let clashing = [("both.txt", true, true), ("new, in both.txt", true, true), ("gone here.txt", false, true), ("gone there.txt", true, false)]
    private var root: URL!

    /// A merge that stopped at a conflict of each kind, with a file that merged by itself.
    private func clash(binary: Bool = false) throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-side-\(UUID().uuidString)").resolvingSymlinksInPath()
        let folder: URL = root
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        func commit(_ message: String) throws {
            try git("add", "-A")
            try git("commit", "-q", "-m", message)
        }
        /// One side's version of each file, or none.
        func write(_ side: String, _ has: ((String, Bool, Bool)) -> Bool) throws {
            for file in clashing {
                if has(file) { try self.write("\(side)\n", to: file.0) } else { try? FileManager.default.removeItem(at: root.appendingPathComponent(file.0)) }
            }
        }
        try git("init", "-q", "-b", "main")
        for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            try git("config", key, value)
        }
        for path in ["both.txt", "gone here.txt", "gone there.txt", "clean.txt"] { try self.write("\(path) at the start\n", to: path) }
        if binary { try self.write("\0start", to: "lamp.bin") }
        try commit("Start")
        try git("checkout", "-q", "-b", "other")
        try write("theirs") { $0.2 }
        if binary { try self.write("\0theirs", to: "lamp.bin") }
        try self.write("theirs\n", to: "clean.txt")
        try commit("Theirs")
        try git("checkout", "-q", "main")
        try write("ours") { $0.1 }
        if binary { try self.write("\0ours", to: "lamp.bin") }
        try commit("Ours")
        XCTAssertThrowsError(try git("merge", "-q", "other"), "it stops at the conflicts")
    }

    private func write(_ text: String, to path: String) throws {
        try text.write(to: root.appendingPathComponent(path), atomically: true, encoding: .utf8)
    }

    @discardableResult private func git(_ arguments: String...) throws -> String {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        if process.terminationStatus != 0 { throw WorkingTree.Failure(message: "git \(arguments.joined(separator: " "))") }
        return String(decoding: output, as: UTF8.self)
    }

    /// Checks each changed file: its kind, and the sides that have it when it is or was in conflict.
    private func check(_ expected: [(String, FileChange.Kind, ConflictSides?)], line: UInt = #line) async throws {
        let status = try await Git.status(in: root, gitDirectory: await Git.gitDirectory(in: root))
        func text(_ path: String, _ kind: FileChange.Kind, _ sides: ConflictSides?) -> String {
            "\(path) \(kind) \(sides.map { "ours \($0.ours), theirs \($0.theirs)" } ?? "-")"
        }
        XCTAssertEqual(status.changes.map { text($0.path, $0.kind, $0.conflict) }.sorted(), expected.map { text($0.0, $0.1, $0.2) }.sorted(), line: line)
    }

    /// Takes a side whole, and checks that the file is that side's, on disk and for git.
    private func checkTaking(_ side: ConflictSide, _ file: (path: String, ours: Bool, theirs: Bool), line: UInt = #line) async throws {
        try await Git.takeSide(side, path: file.path, in: root)
        let text = side == .ours ? (file.ours ? "ours\n" : nil) : (file.theirs ? "theirs\n" : nil)
        XCTAssertEqual(try? String(contentsOf: root.appendingPathComponent(file.path), encoding: .utf8), text, "\(file.path) on disk", line: line)
        XCTAssertEqual(try? git("show", ":0:\(file.path)"), text, "\(file.path) in the index", line: line)
        XCTAssertEqual(try git("ls-files", "--unmerged", "--", file.path), "", line: line)
    }

    /// The bar over a file without markers says how the sides differ, never that nothing is left to do.
    @MainActor func testOneWithoutMarkersIsTakenWhole() async throws {
        try clash(binary: true)
        let (store, project, _) = openMerge(root, for: self)
        let viewer = store.viewer
        for (path, conflicts, whole) in [("both.txt", 1, nil), ("gone here.txt", 0, ConflictSides(theirs: true)), ("gone there.txt", 0, ConflictSides(ours: true)),
                                         ("lamp.bin", 0, ConflictSides(ours: true, theirs: true))] {
            project.selectedChangeID = ChangeRow.fileID(path)
            try await settleMerge(store, project) { viewer.request?.path == path }
            XCTAssertEqual(viewer.conflictCount, conflicts, path)
            XCTAssertEqual(store.wholeConflict(try XCTUnwrap(viewer.request), in: project), whole, path)
        }
    }

    func testEitherSideCanBeTakenWholeUntilTheMergeIsDone() async throws {
        let both = ConflictSides(ours: true, theirs: true)
        // As the merge left them, and once each was added as it is.
        for added in [false, true] {
            try clash()
            if added {
                try git("add", "-A")
                // The one gone there is as HEAD has it now, so it is no change at all.
                try await check([("both.txt", .modified, both), ("clean.txt", .modified, nil), ("new, in both.txt", .modified, both),
                                 ("gone here.txt", .added, ConflictSides(theirs: true))])
            } else {
                try await check(clashing.map { ($0.0, .conflicted, ConflictSides(ours: $0.1, theirs: $0.2)) } + [("clean.txt", .modified, nil)])
            }
            for file in clashing {
                for side in [ConflictSide.theirs, .ours, .theirs] { try await checkTaking(side, file) }
            }
            // A merge that is done is done, though git still remembers what clashed.
            try git("commit", "-q", "-m", "Merged")
            try write("later\n", to: "both.txt")
            try await check([("both.txt", .modified, nil)])
            do {
                try await Git.takeSide(.ours, path: "both.txt", in: root)
                XCTFail("nothing to take")
            } catch {}
            XCTAssertEqual(try String(contentsOf: root.appendingPathComponent("both.txt"), encoding: .utf8), "later\n")
        }
    }
}
