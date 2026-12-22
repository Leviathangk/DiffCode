import XCTest
@testable import DifKit

/// Outside the staging-area mode, a tick on a new file is git's too: ticking an unversioned file adds it to git and it
/// moves up among the changes; unticking a new file takes it out again. Against a real repository.
final class TickAddsFilesTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-tick-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
        try write("app.txt")
        try git("add", "-A")
        try git("commit", "-q", "-m", "first")
        try write("app.txt", "changed\n")
        try write("docs/plan.md")
        try write("docs/spec.md")
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: root)
    }

    private func write(_ path: String, _ text: String = "x\n") throws {
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    /// Waits for the lists to be read again and to say `expected` (kind and path of each change, sorted).
    @MainActor private func settle(_ project: Project, _ expected: [String], file: StaticString = #filePath,
                                   line: UInt = #line) async throws {
        for _ in 0..<200 {
            if !project.isRefreshing, listed(project) == expected { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(listed(project), expected, file: file, line: line)
    }

    @MainActor private func listed(_ project: Project) -> [String] {
        project.changes.map { "\($0.kind) \($0.path)" }.sorted()
    }

    @MainActor private func change(_ path: String, in project: Project) throws -> FileChange {
        try XCTUnwrap(project.changes.first { $0.path == path })
    }

    @MainActor func testATickAddsTheFileAndTakingItAwayTakesItOutAgain() async throws {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        try await settle(project, ["modified app.txt", "untracked docs/plan.md", "untracked docs/spec.md"])

        let plan = try change("docs/plan.md", in: project)
        project.setIncluded(true, [plan])
        XCTAssertTrue(project.isIncluded(plan), "the tick shows at once")
        await store.trackingWork?.value
        try await settle(project, ["added docs/plan.md", "modified app.txt", "untracked docs/spec.md"])
        XCTAssertTrue(project.isIncluded(try change("docs/plan.md", in: project)))
        XCTAssertEqual(project.commitOverrides, [:], "the file's state holds the tick now")
        XCTAssertEqual(ChangeTree.group(of: try change("docs/plan.md", in: project)), "changes", "it moved up among the changes")

        // Unticking a modified file stays a tick of the commit only.
        project.setIncluded(false, [try change("app.txt", in: project)])
        // Unticking the new file takes it out of git again.
        project.setIncluded(false, [try change("docs/plan.md", in: project)])
        await store.trackingWork?.value
        try await settle(project, ["modified app.txt", "untracked docs/plan.md", "untracked docs/spec.md"])
        XCTAssertFalse(project.isIncluded(try change("docs/plan.md", in: project)))
        XCTAssertFalse(project.isIncluded(try change("app.txt", in: project)), "its tick is untouched")
        XCTAssertEqual(project.commitOverrides, ["app.txt": false])
        XCTAssertTrue(fm.fileExists(atPath: root.appendingPathComponent("docs/plan.md").path), "the file stays on disk")

        // ⌘Z takes the last step back: the file is added again, and ticked.
        store.undoEdit()
        try await settle(project, ["added docs/plan.md", "modified app.txt", "untracked docs/spec.md"])
        XCTAssertTrue(project.isIncluded(try change("docs/plan.md", in: project)))
    }

    @MainActor func testTicksClickedQuicklyAreAllCarriedOutAndATakenBackOneIsNot() async throws {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        try await settle(project, ["modified app.txt", "untracked docs/plan.md", "untracked docs/spec.md"])
        let plan = try change("docs/plan.md", in: project), spec = try change("docs/spec.md", in: project)
        project.setIncluded(true, [plan])
        project.setIncluded(true, [spec])
        project.setIncluded(false, [spec])
        await store.trackingWork?.value
        try await settle(project, ["added docs/plan.md", "modified app.txt", "untracked docs/spec.md"])
        XCTAssertFalse(project.isIncluded(try change("docs/spec.md", in: project)))
    }

    @MainActor func testTheCommitTakesAFileTickedJustBefore() async throws {
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        try await settle(project, ["modified app.txt", "untracked docs/plan.md", "untracked docs/spec.md"])
        project.setIncluded(true, [try change("docs/plan.md", in: project)])
        // Right away, while git may still be adding it.
        let (result, _) = try await store.commitTicked(in: project, message: "Add the plan", amend: false)
        XCTAssertEqual(result.fileCount, 2)
        try await settle(project, ["untracked docs/spec.md"])
    }

    /// In the staging-area mode a tick takes the file to the other part of the list, and the highlight on to the next file
    /// of its own part (D#156), so that the list stays where it is.
    @MainActor func testAStagedFilesHighlightGoesOnToTheNextOne() async throws {
        for name in ["a/one.txt", "a/two.txt", "b.txt", "c.txt"] { try write(name) }
        try git("add", "a", "b.txt", "c.txt")
        try git("commit", "-q", "-m", "more")
        for name in ["a/one.txt", "a/two.txt", "b.txt", "c.txt"] { try write(name, "changed\n") }
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let project = Project(url: root)
        store.addInstalled(project)
        store.selectedProjectID = project.id
        project.usesStagingArea = true
        project.refresh()
        defer { project.stopWatching() }
        // In the list: a/one, a/two, app, b, c, then the new files docs/plan and docs/spec.
        func staged() -> [String] { project.changes.filter { $0.stage == .staged }.map(\.path).sorted() }
        func wait(_ expected: [String], line: UInt = #line) async throws {
            for _ in 0..<200 {
                if !store.isApplyingEdit, !project.isRefreshing, project.isStaging, staged() == expected { return }
                try await Task.sleep(nanoseconds: 20_000_000)
            }
            XCTAssertTrue(project.isStaging, line: line)
            XCTAssertEqual(staged(), expected, line: line)
        }
        func row(_ path: String) -> String { ChangeRow.fileID(path) }
        func pick(_ id: String) { (project.selectedChangeID, project.selectedChangeIDs) = (id, [id]) }
        func part(_ path: String, _ stage: FileChange.Stage) throws -> FileChange {
            try XCTUnwrap(project.changes.first { $0.path == path && $0.stage == stage })
        }
        try await wait([])

        pick(row("b.txt"))
        project.setIncluded(true, [try part("b.txt", .unstaged)])
        XCTAssertEqual(project.selectedChangeID, row("c.txt"))
        XCTAssertEqual(project.selectedChangeIDs, [row("c.txt")])
        XCTAssertEqual(store.viewer.request?.path, "c.txt", "on screen too")
        try await wait(["b.txt"])
        XCTAssertEqual(project.selectedChangeID, row("c.txt"))
        // Another file's tick leaves the highlight where it is.
        project.setIncluded(true, [try part("a/one.txt", .unstaged)])
        try await wait(["a/one.txt", "b.txt"])
        XCTAssertEqual(project.selectedChangeID, row("c.txt"))

        // A folder's row goes with its last file, and the file after it is the next. Past the last file, the one before.
        pick("d:changes:a")
        store.toggleIncludedSelection(in: project)
        try await wait(["a/one.txt", "a/two.txt", "b.txt"])
        XCTAssertEqual(project.selectedChangeID, row("app.txt"))
        pick(row("docs/spec.md"))
        store.toggleIncludedSelection(in: project)
        try await wait(["a/one.txt", "a/two.txt", "b.txt", "docs/spec.md"])
        XCTAssertEqual(project.selectedChangeID, row("docs/plan.md"))
        // A file in a folded folder is taken only when no other is left.
        project.collapsed.insert("d:unversioned:docs")
        pick(row("c.txt"))
        store.toggleIncludedSelection(in: project)
        XCTAssertEqual(project.selectedChangeID, row("app.txt"))
        try await wait(["a/one.txt", "a/two.txt", "b.txt", "c.txt", "docs/spec.md"])

        // Taken out of the index, the same the other way; with none left, the file's other half has the highlight.
        let b = try part("b.txt", .staged)
        pick(ChangeRow.fileID(b))
        project.setIncluded(false, [b])
        try await wait(["a/one.txt", "a/two.txt", "c.txt", "docs/spec.md"])
        XCTAssertEqual(project.selectedChangeID, ChangeRow.fileID(try part("c.txt", .staged)))
        project.setIncluded(false, project.changes.filter { $0.stage == .staged })
        try await wait([])
        XCTAssertEqual(project.selectedChangeID, row("c.txt"))
    }
}
