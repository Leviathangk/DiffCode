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

    /// `diffcode a b` (#198) leaves both sides in one request: whole paths, or files on servers.
    func testALinkCanAskForAComparison() throws {
        let requests = base.appendingPathComponent("requests")
        try FileManager.default.createDirectory(at: requests, withIntermediateDirectories: true)
        func ask(_ said: String, as what: String = "compare") throws -> OpenRequest? {
            let id = UUID().uuidString
            try Data(said.utf8).write(to: requests.appendingPathComponent(id))
            defer { XCTAssertFalse(FileManager.default.fileExists(atPath: requests.appendingPathComponent(id).path), "a request is taken") }
            return OpenRequest(URL(string: "diffcode://\(what)/\(id)")!, requests: requests)
        }
        let one = URL(fileURLWithPath: "/work/a b.yml"), there = URL(string: "ssh://me@web1/etc/hosts")!
        XCTAssertEqual(try ask("/work/a b.yml\0me@web1:/etc/hosts"), .compare([one, there]))
        XCTAssertEqual(try ask("me@web1:/etc/hosts\0web2:"), .compare([there, URL(string: "ssh://web2/etc/hosts")!]))
        for said in ["/work/a.yml", "/work/a.yml\0b.yml", "/a\0/b\0/c", "web1:\0web2:", ""] { XCTAssertNil(try ask(said), said) }
        XCTAssertNil(try ask("/work/a.yml\0/work/b.yml", as: "open"), "a folder's request names one path")
    }

    /// The `diffcode` script as it is installed, with `open` and `getconf` of the test's own in front: what it asks the
    /// app for, or what it says.
    func testTheCommandComparesTwoFilesOrFolders() throws {
        let app = base.appendingPathComponent("DiffCode.app/Contents/Resources"), bin = base.appendingPathComponent("bin")
        let work = base.appendingPathComponent("work"), temporary = base.appendingPathComponent("tmp")
        for folder in [app, bin, work.appendingPathComponent("dev"), work.appendingPathComponent("prod"), temporary] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        let script = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../Scripts/diffcode").standardizedFileURL
        try FileManager.default.copyItem(at: script, to: app.appendingPathComponent("diffcode"))
        func stand(_ name: String, _ text: String) throws {
            let url = bin.appendingPathComponent(name)
            try Data("#!/bin/sh\n\(text)\n".utf8).write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        }
        try stand("open", "printf '%s' \"$3\"")
        try stand("getconf", "printf '%s/' \"$TEST_TEMP\"")
        try Data("a: 1\n".utf8).write(to: work.appendingPathComponent("one file.yml"))
        try Data("a: 2\n".utf8).write(to: work.appendingPathComponent("two.yml"))
        func run(_ arguments: String...) throws -> (status: Int32, link: String, asked: String, error: String) {
            let process = Process(), out = Pipe(), error = Pipe()
            process.executableURL = app.appendingPathComponent("diffcode")
            process.arguments = arguments
            process.currentDirectoryURL = work
            process.environment = ["PATH": bin.path + ":/usr/bin:/bin", "HOME": base.path, "TEST_TEMP": temporary.path]
            (process.standardOutput, process.standardError) = (out, error)
            try process.run()
            let said = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            let wrong = String(decoding: error.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            process.waitUntilExit()
            let request = temporary.appendingPathComponent("DiffCode-open/" + (said.split(separator: "/").last.map(String.init) ?? "-"))
            return (process.terminationStatus, String(said.prefix { $0 != "/" }) + (said.contains("//compare/") ? "compare" : said.contains("//open/") ? "open" : ""),
                    (try? String(contentsOf: request, encoding: .utf8)) ?? "", wrong)
        }
        // As the shell there names the folder: /private/var for /var.
        let real = URL(fileURLWithPath: work.path.withCString { String(cString: realpath($0, nil)) }).path
        let files = try run("one file.yml", "./two.yml")
        XCTAssertEqual([files.link, files.asked, files.error], ["diffcode:compare", "\(real)/one file.yml\0\(real)/two.yml", ""])
        XCTAssertEqual(try run("dev", "prod/").asked, "\(real)/dev\0\(real)/prod")
        XCTAssertEqual(try run("two.yml", "me@web1:/etc/app.yml").asked, "\(real)/two.yml\0me@web1:/etc/app.yml")
        XCTAssertEqual(try run("web1:/etc/hosts", "web2:").asked, "web1:/etc/hosts\0web2:")
        XCTAssertEqual(try run("ssh://me@web1:2222/etc/hosts", "web2:~/hosts").asked, "ssh://me@web1:2222/etc/hosts\0web2:~/hosts")
        // One folder goes on opening as before.
        let folder = try run("dev")
        XCTAssertEqual([folder.link, folder.asked], ["diffcode:open", "\(real)/dev"])
        // What cannot be compared is said in the terminal, and nothing opens.
        for (sides, words) in [(["two.yml", "gone.yml"], "no such file or folder: gone.yml"), (["dev", "two.yml"], "one is a folder"),
                               (["dev", "web1:/etc"], "both are on this Mac"), (["two.yml", "web1:"], "name the file"),
                               (["two.yml", "/gone:x"], "no such file or folder"), (["two.yml", "https://example.com/a"], "no such file or folder"),
                               (["two.yml", "/dev/null"], "not a file or folder")] {
            let said = try run(sides[0], sides[1])
            XCTAssertEqual(said.status, 1)
            XCTAssertTrue(said.error.contains(words) && said.link.isEmpty, "\(sides): \(said)")
        }
        let many = try run("a", "b", "c")
        XCTAssertTrue(many.status == 2 && many.error.contains("usage:"))
        XCTAssertTrue(try run("--help").link.hasPrefix("usage: diffcode [folder]"))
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
