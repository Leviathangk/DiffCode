import XCTest
@testable import DifKit

/// A folder in a window of its own (#27): which repositories it stands for, how a window is known, and the links the
/// `diffcode` command hands folders over with.
final class FolderWindowTests: XCTestCase {
    private var base: URL!

    override func setUp() async throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("dif-folders-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        for path in ["work/app/src", "work/site", "empty"] {
            try FileManager.default.createDirectory(at: base.appendingPathComponent(path), withIntermediateDirectories: true)
        }
        for path in ["work/app", "work/site"] { try git(base.appendingPathComponent(path), "init", "-q", "-b", "main") }
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: base)
    }

    private func git(_ directory: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = directory
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    private func real(_ url: URL) -> String { url.resolvingSymlinksInPath().path }

    /// A folder in a repository opens that repository, known by it wherever in it the folder was; a folder holding
    /// repositories opens them, known by itself; one with none opens no window.
    func testAFolderStandsForItsRepositories() async throws {
        let app = base.appendingPathComponent("work/app")
        let foundInSource = await SingleRepository.find(app.appendingPathComponent("src"), depth: 2)
        let inSource = try XCTUnwrap(foundInSource)
        XCTAssertTrue(inSource.inRepository)
        // Git names the temporary folder by its real path (/private/var for /var).
        XCTAssertEqual(inSource.roots.map(real), [real(app)])
        XCTAssertEqual(real(URL(fileURLWithPath: inSource.identity)), real(app))
        XCTAssertEqual(inSource.title, "app")
        let foundAtRoot = await SingleRepository.find(app, depth: 2)
        let atRoot = try XCTUnwrap(foundAtRoot)
        XCTAssertEqual(atRoot.identity, inSource.identity)

        let work = base.appendingPathComponent("work")
        let foundBoth = await SingleRepository.find(work, depth: 2)
        let both = try XCTUnwrap(foundBoth)
        XCTAssertFalse(both.inRepository)
        XCTAssertEqual(both.roots.map(\.lastPathComponent), ["app", "site"])
        XCTAssertEqual(both.identity, work.path)
        XCTAssertEqual(both.title, "work")

        let none = await SingleRepository.find(base.appendingPathComponent("empty"), depth: 2)
        XCTAssertNil(none)
    }

    /// The command's links: the main window, and a folder named in a request file, which is taken. Anything else,
    /// a link that names no request among them, opens nothing.
    func testLinksOpenWhatTheCommandAskedFor() throws {
        let requests = base.appendingPathComponent("requests")
        try FileManager.default.createDirectory(at: requests, withIntermediateDirectories: true)
        XCTAssertEqual(OpenRequest(URL(string: "diffcode://main")!, requests: requests), .main)

        let id = UUID().uuidString
        try Data("/Users/me/work/app".utf8).write(to: requests.appendingPathComponent(id))
        XCTAssertEqual(OpenRequest(URL(string: "diffcode://open/\(id)")!, requests: requests),
                       .folder(URL(fileURLWithPath: "/Users/me/work/app", isDirectory: true)))
        XCTAssertFalse(FileManager.default.fileExists(atPath: requests.appendingPathComponent(id).path), "a request is taken")
        XCTAssertNil(OpenRequest(URL(string: "diffcode://open/\(id)")!, requests: requests), "and taken once")

        // A path of its own, or the way out of the requests folder, is no request.
        try Data("/etc".utf8).write(to: base.appendingPathComponent("outside"))
        XCTAssertNil(OpenRequest(URL(string: "diffcode://open/..%2Foutside")!, requests: requests))
        XCTAssertNil(OpenRequest(URL(string: "diffcode://open/Users/me/work")!, requests: requests))
        let relative = UUID().uuidString
        try Data("work/app".utf8).write(to: requests.appendingPathComponent(relative))
        XCTAssertNil(OpenRequest(URL(string: "diffcode://open/\(relative)")!, requests: requests))
        XCTAssertNil(OpenRequest(URL(string: "diffcode://elsewhere")!, requests: requests))
        XCTAssertNil(OpenRequest(URL(fileURLWithPath: "/Users/me/work/app"), requests: requests))
    }

    /// The command that links `diffcode` survives a path with quotes in it, in the shell and in AppleScript.
    @MainActor
    func testTheLinkCommandQuotesThePath() {
        XCTAssertEqual(CommandLineTool.linkCommand(to: "/Applications/DiffCode.app/Contents/Resources/diffcode"),
                       "mkdir -p /usr/local/bin && ln -sf '/Applications/DiffCode.app/Contents/Resources/diffcode' '/usr/local/bin/diffcode'")
        XCTAssertEqual(CommandLineTool.shellQuoted("/Users/me/Bob's Apps/x"), "'/Users/me/Bob'\\''s Apps/x'")
        XCTAssertEqual(CommandLineTool.appleScriptQuoted(#"ln -sf '/a "b"\c'"#), #""ln -sf '/a \"b\"\\c'""#)
    }
}
