import XCTest
@testable import DifKit

/// The projects listed by their last change (#142).
@MainActor
final class ProjectOrderTests: XCTestCase {
    private var folder: URL!
    private var store: AppStore!
    private var order: ProjectOrder!

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-order-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        order = Settings.shared.projectOrder
        store = AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false))
    }

    override func tearDown() async throws {
        store.reorderTask?.cancel()
        Settings.shared.projectOrder = order
        Settings.shared.save()
        try? FileManager.default.removeItem(at: folder)
    }

    private func git(_ dir: URL, at time: Int? = nil, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"] + arguments
        process.currentDirectoryURL = dir
        if let time {
            process.environment = ProcessInfo.processInfo.environment
                .merging(["GIT_COMMITTER_DATE": "\(time) +0000", "GIT_AUTHOR_DATE": "100000000 +0000"]) { _, new in new }
        }
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    /// A repository whose one commit was made at `time`.
    private func repository(_ name: String, committed time: Int) throws -> Project {
        let url = folder.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try git(url, "init", "-q", "-b", "main")
        try Data("one\n".utf8).write(to: url.appendingPathComponent("a.txt"))
        try git(url, "add", "-A")
        try git(url, at: time, "commit", "-q", "-m", "Start")
        return Project(url: url)
    }

    private func write(_ text: String, to file: String, in project: Project, at time: Int) throws {
        let url = project.url.appendingPathComponent(file)
        try Data(text.utf8).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: TimeInterval(time))], ofItemAtPath: url.path)
    }

    private func settled(_ condition: () -> Bool, _ what: String) async throws {
        for _ in 0..<400 { if condition() { break }; try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(condition(), what)
    }

    private var listed: [String] {
        store.projectLines.map { line in
            switch line {
            case .group(let index, _): return "[\((store.projectGroups[index] as NSString).lastPathComponent)]"
            case .project(let row): return String(repeating: "  ", count: row.depth) + store.projects[row.index].url.lastPathComponent
            }
        }
    }

    func testARepositoryIsAsNewAsTheNewestThingInsideIt() {
        // 0 holds 2, which holds 3; 4 has not been looked at yet, and nor has 5, inside 1.
        let parents: [Int?] = [nil, nil, 0, 2, nil, 1]
        XCTAssertEqual(ProjectTree.recentOrder(changed: [10, 20, 5, 30, nil, nil], parents: parents), [4, 0, 2, 3, 1, 5])
        XCTAssertEqual(ProjectTree.recentOrder(changed: [7, 7, 7], parents: [nil, nil, nil]), [0, 1, 2], "a tie keeps the list's order")
    }

    func testAGroupGoesWhereTheNewestOfItsRepositoriesDoes() {
        let paths = ["/solo", "/g/old", "/last", "/g/new", "/g/new/inner"]
        store.projects = paths.map { Project(url: URL(fileURLWithPath: $0)) }
        store.projectGroups = ["/g"]
        store.projectChanges = ["/solo": 50, "/g/old": 1, "/last": 40, "/g/new": 2, "/g/new/inner": 60]
        Settings.shared.projectOrder = .manual
        XCTAssertEqual(listed, ["solo", "[g]", "  old", "  new", "    inner", "last"])
        Settings.shared.projectOrder = .recent
        XCTAssertEqual(listed, ["[g]", "  new", "    inner", "  old", "solo", "last"])
        // What steps through the projects goes the same way, folded or not.
        store.collapsedProjects = ["/g"]
        XCTAssertEqual(listed, ["[g]", "solo", "last"])
        XCTAssertEqual(store.projectsAsListed.map(\.key), ["/g/new", "/g/new/inner", "/g/old", "/solo", "/last"])
        XCTAssertEqual(store.projects.map(\.key), paths, "the user's own order is kept")
    }

    func testUncommittedEditsCountAsWellAsTheLastCommit() async throws {
        let early = try repository("early", committed: 1_000_000_000)
        let edited = try repository("edited", committed: 1_100_000_000)
        let late = try repository("late", committed: 1_200_000_000)
        store.projects = [early, edited, late]
        store.setProjectOrder(.recent)
        try await settled({ store.reorderTask == nil }, "every project was looked at")
        XCTAssertEqual(listed, ["late", "edited", "early"])
        XCTAssertEqual(early.lastChange, 1_000_000_000)

        // A file edited, and a new one, neither committed; the list stays as it is until it is told to look again.
        try write("two\n", to: "a.txt", in: edited, at: 1_300_000_000)
        try write("new\n", to: "b.txt", in: early, at: 1_250_000_000)
        for project in store.projects { project.refresh() }
        try await settled({ !store.projects.contains(where: \.isBeingRead) }, "read again")
        XCTAssertEqual(edited.lastChange, 1_300_000_000)
        XCTAssertEqual(listed, ["late", "edited", "early"], "nothing moves while DiffCode is in use")
        store.reorderProjects(after: 0.2, within: 2)
        XCTAssertEqual(listed, ["late", "edited", "early"], "nor under a click that brings it back")
        try await settled({ store.reorderTask == nil }, "taken")
        XCTAssertEqual(listed, ["edited", "early", "late"])

        // A file deleted: when its folder last changed, which is now. A date in the future counts as now.
        try FileManager.default.removeItem(at: late.url.appendingPathComponent("a.txt"))
        try write("three\n", to: "b.txt", in: early, at: 4_000_000_000)
        for project in store.projects { project.refresh() }
        try await settled({ !store.projects.contains(where: \.isBeingRead) }, "read again")
        let now = Date().timeIntervalSince1970
        XCTAssertEqual(try XCTUnwrap(late.lastChange), now, accuracy: 60)
        XCTAssertLessThanOrEqual(try XCTUnwrap(early.lastChange), now)

        store.setProjectOrder(.manual)
        XCTAssertEqual(listed, ["early", "edited", "late"])
    }

    func testAWindowWhoseProjectsWereReadBeforeTheOrderWasPickedElsewhereReadsThemAgain() async throws {
        Settings.shared.projectOrder = .manual
        let early = try repository("early", committed: 1_000_000_000), late = try repository("late", committed: 1_200_000_000)
        store.projects = [early, late]
        for project in store.projects { project.refresh() }
        try await settled({ !store.projects.contains(where: \.isBeingRead) }, "read")
        XCTAssertNil(late.lastChange, "nothing extra is looked at in the user's own order")
        Settings.shared.projectOrder = .recent
        store.reorderProjects(after: 0, within: 5)
        try await settled({ store.reorderTask == nil }, "taken")
        XCTAssertEqual(listed, ["late", "early"])
    }

    func testAProjectJustAddedGoesFirstUntilTheListIsReadAgain() async throws {
        Settings.shared.projectOrder = .recent
        let a = try repository("a", committed: 1_100_000_000), b = try repository("b", committed: 1_000_000_000)
        store.projects = [b]
        b.refresh()
        try await settled({ !b.isBeingRead }, "read")
        store.takeProjectChanges()
        store.projects.append(a)
        XCTAssertEqual(listed, ["a", "b"])
        // Removed, nothing of it is kept.
        store.projects = [b]
        store.takeProjectChanges()
        XCTAssertEqual(store.projectChanges, [b.key: 1_000_000_000])
    }
}
