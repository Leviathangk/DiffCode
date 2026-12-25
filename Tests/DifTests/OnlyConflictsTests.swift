import XCTest
@testable import DifKit

/// The Changes list with the files in conflict alone (#195). The same cases as in `only_conflicts.rs`.
final class OnlyConflictsTests: XCTestCase {
    private var root: URL!
    private let clashing = ["app/one.txt", "app/two.txt", "lib/three.txt"]

    /// A merge that brings `clashing` in conflict, and `app/calm.txt` and `web/new.txt` without.
    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("dif-only-conflicts-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"),
                             ("core.autocrlf", "false")] {
            try git("config", key, value)
        }
        try commit("start", clashing + ["app/calm.txt"])
        try git("checkout", "-q", "-b", "other")
        try commit("theirs", clashing + ["app/calm.txt", "web/new.txt"])
        try git("checkout", "-q", "main")
        try commit("ours", clashing)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: root) }

    private func write(_ text: String, _ path: String) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try (text + "\n").write(to: url, atomically: true, encoding: .utf8)
    }

    private func commit(_ text: String, _ paths: [String]) throws {
        for path in paths { try write(text, path) }
        try git("add", "-A")
        try git("commit", "-q", "-m", text)
    }

    private func git(_ arguments: String..., failing: Bool = false) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus == 0, !failing, "git \(arguments.joined(separator: " "))")
    }

    /// The paths of the rows, in their order, as the list has them.
    @MainActor private func rows(_ store: AppStore, _ project: Project) -> [String] {
        ChangeTree.rows(from: project.listedFrom, changes: project.shown, flat: store.settings.flatList, collapsed: project.collapsed,
                        filter: project.filter, splitUnversioned: true).compactMap { $0.file?.path }
    }

    @MainActor private func picked(_ project: Project) -> String? { project.selectedChangeID.map { ChangeRow.path(ofFileID: $0) } }

    @MainActor func testTheListHoldsTheConflictsAloneUntilTheLastIsResolved() async throws {
        try git("merge", "-q", "other", failing: true)
        let (store, project, _) = openMerge(root, for: self)
        try await settleMerge(store, project) { project.status.conflictCount == 3 && project.listed.count == 5 }
        project.selectedChangeID = ChangeRow.fileID("app/calm.txt")
        project.selectedChangeIDs = [ChangeRow.fileID("app/calm.txt"), ChangeRow.fileID("web/new.txt")]
        project.collapsed = Set(ChangeTree.rows(changes: project.listed, flat: false, collapsed: [], filter: "", splitUnversioned: true)
            .filter { $0.file == nil }.map(\.id))
        XCTAssertEqual(rows(store, project), [])
        let ticked = project.includedChanges.map(\.path)

        store.showOnlyConflicts(true, in: project)
        XCTAssertEqual(rows(store, project), clashing, "out of their folded folders")
        XCTAssertEqual(picked(project), "app/one.txt", "the one picked is not among them")
        XCTAssertEqual(store.selectedChanges(in: project).map(\.path), ["app/one.txt"])
        XCTAssertEqual(project.selectedChangeIDs, [ChangeRow.fileID("app/one.txt")], "nor when the rest is back")
        XCTAssertEqual(project.includedChanges.map(\.path), ticked, "a commit takes what it took")
        XCTAssertEqual(project.listed.count, 5)
        XCTAssertEqual(store.visibleChanges(in: project).map(\.path), clashing, "a tick of the list's heading takes no more")
        // The words typed over the list look among them.
        project.filter = "app"
        XCTAssertEqual(rows(store, project), ["app/one.txt", "app/two.txt"])
        project.filter = "calm"
        XCTAssertEqual(rows(store, project), [])
        project.filter = ""

        // Resolved, a file leaves the list and the highlight goes on: to the next one, or back from the last.
        try await settleMerge(store, project) { store.viewer.request?.path == "app/one.txt" }
        project.selectedChangeID = ChangeRow.fileID("app/two.txt")
        try resolve("app/two.txt", store, project)
        try await settleMerge(store, project) { store.viewer.request?.path == "lib/three.txt" && project.status.conflictCount == 2 }
        XCTAssertEqual(rows(store, project), ["app/one.txt", "lib/three.txt"])
        try resolve("lib/three.txt", store, project)
        try await settleMerge(store, project) { store.viewer.request?.path == "app/one.txt" && project.status.conflictCount == 1 }
        XCTAssertEqual([picked(project)], rows(store, project))

        // The last one: every file is back, and the next merge starts with every file too.
        try resolve("app/one.txt", store, project)
        try await settleMerge(store, project) { project.status.conflictCount == 0 }
        XCTAssertFalse(project.onlyConflicts)
        XCTAssertEqual(picked(project), "app/one.txt")
        XCTAssertEqual(rows(store, project), ["app/calm.txt"] + clashing, "web is folded, as it was")
    }

    @MainActor private func resolve(_ path: String, _ store: AppStore, _ project: Project) throws {
        try write("both", path)
        store.markResolved(path, in: project)
        XCTAssertNil(store.dialog, "no markers left to ask about")
    }

    @MainActor func testAClickShowsEveryFileAgain() async throws {
        try git("merge", "-q", "other", failing: true)
        let (store, project, _) = openMerge(root, for: self)
        try await settleMerge(store, project) { project.status.conflictCount == 3 }
        project.selectedChangeID = ChangeRow.fileID("lib/three.txt")
        store.showOnlyConflicts(true, in: project)
        XCTAssertEqual(picked(project), "lib/three.txt", "a conflict that is picked stays")
        // Resolved elsewhere, in a terminal say: nothing goes on by itself.
        try write("both", "lib/three.txt")
        try git("add", "lib/three.txt")
        project.refresh()
        try await settleMerge(store, project) { project.status.conflictCount == 2 }
        XCTAssertEqual(picked(project), "lib/three.txt")
        store.showOnlyConflicts(false, in: project)
        XCTAssertEqual(rows(store, project).count, 5)
        XCTAssertEqual(picked(project), "lib/three.txt")
    }

    /// Git is in the middle of nothing after these, and the files are in conflict all the same.
    @MainActor func testConflictsOfAStashBroughtBackAreToldFromTheRest() async throws {
        try commit("start", ["web/new.txt"])
        try write("stashed", "app/one.txt")
        try write("stashed", "web/new.txt")
        try git("stash", "-q")
        try commit("later", ["app/one.txt"])
        try git("stash", "pop", "-q", failing: true)
        let (store, project, _) = openMerge(root, for: self)
        try await settleMerge(store, project) { project.status.conflictCount == 1 }
        XCTAssertNil(project.status.operation)
        XCTAssertEqual(rows(store, project), ["app/one.txt", "web/new.txt"])
        store.showOnlyConflicts(true, in: project)
        XCTAssertEqual(rows(store, project), ["app/one.txt"])
    }

    /// In the staging-area mode (#35), adding a file is what resolves it.
    @MainActor func testStagedInTheListTheHighlightGoesOnToo() async throws {
        try git("merge", "-q", "other", failing: true)
        let (store, project, _) = openMerge(root, staging: true, for: self)
        try await settleMerge(store, project) { project.isStaging && project.status.conflictCount == 3 }
        store.showOnlyConflicts(true, in: project)
        XCTAssertEqual(rows(store, project), clashing)
        XCTAssertEqual(picked(project), "app/one.txt")
        try resolve("app/one.txt", store, project)
        try await settleMerge(store, project) { store.viewer.request?.path == "app/two.txt" && project.status.conflictCount == 2 }
        XCTAssertEqual(rows(store, project), ["app/two.txt", "lib/three.txt"])
    }
}
