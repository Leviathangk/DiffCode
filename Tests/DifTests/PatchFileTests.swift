import XCTest
@testable import DifKit

/// Patch files (#141), applied to a clone by git itself: what comes out must be what the patch was made from.
class PatchFileTests: XCTestCase {
    private var folder: URL!
    fileprivate var root: URL!
    /// The repository as DiffCode reaches it.
    fileprivate var repo: URL { root }

    override func setUpWithError() throws {
        let made = FileManager.default.temporaryDirectory.appendingPathComponent("dif-patch-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: made.appendingPathComponent("shop"), withIntermediateDirectories: true)
        // As git names it: /private/var, not /var.
        folder = URL(fileURLWithPath: made.path.withCString { String(cString: realpath($0, nil)) })
        root = folder.appendingPathComponent("shop")
        try git(root, "init", "-q", "-b", "main")
        // Whatever the computer's own setting: with `input`, git makes a new file's CRLF into LF as it takes it in.
        try git(root, "config", "core.autocrlf", "false")
        try write("cart.py", Data("one\ntwo\nthree\n".utf8))
        try write("old name.txt", Data("a\nb\nc\nd\ne\nf\n".utf8))
        try write("gone.txt", Data("goodbye\n".utf8))
        try write("windows.txt", Data("first\r\nsecond\r\nthird\r\n".utf8))
        try write("gbk.txt", Data([0xB9, 0xBA, 0xCE, 0xEF, 0xB3, 0xB5, 0x0A] + Array("end".utf8)))
        try write("logo.bin", binary(0))
        try commit("Start the shop")
        // Settings as unhelpful to patches as they get.
        for (key, value) in [("diff.noprefix", "true"), ("diff.mnemonicPrefix", "true"), ("diff.submodule", "log"), ("diff.context", "0"),
                             ("color.diff", "always"), ("format.attach", "part"), ("format.coverLetter", "auto"), ("format.noprefix", "true"),
                             ("format.signOff", "true"), ("log.showRoot", "false")] {
            try git(root, "config", key, value)
        }
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: folder)
    }

    private func binary(_ seed: UInt8) -> Data { Data((0..<2000).map { UInt8($0 * 7 % 251) ^ seed }) }

    @discardableResult
    private func git(_ dir: URL, _ arguments: String...) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                             "-c", "core.autocrlf=false"] + arguments
        process.currentDirectoryURL = dir
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        try process.run()
        let output = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
        return String(decoding: output, as: UTF8.self).trimmingCharacters(in: .newlines)
    }

    private func write(_ name: String, _ data: Data) throws { try data.write(to: root.appendingPathComponent(name)) }

    @discardableResult
    private func commit(_ message: String) throws -> String {
        try git(root, "add", "-A")
        try git(root, "commit", "-q", "--allow-empty", "-m", message)
        return try git(root, "rev-parse", "HEAD")
    }

    /// A clone of the repository as it is now.
    private func clone(_ name: String) throws -> URL {
        let url = folder.appendingPathComponent(name)
        try git(folder, "clone", "-q", root.path, url.path)
        return url
    }

    private func patch(_ data: Data) throws -> String {
        let url = folder.appendingPathComponent("made.patch")
        try data.write(to: url)
        return url.path
    }

    private func tree(_ dir: URL) throws -> String { try git(dir, "rev-parse", "HEAD^{tree}") }

    /// Everything a change can do to a file.
    private func changeEverything() throws {
        try write("cart.py", Data("one\nTWO\nthree\nfour".utf8))
        try FileManager.default.moveItem(at: root.appendingPathComponent("old name.txt"), to: root.appendingPathComponent("新名字.txt"))
        try FileManager.default.removeItem(at: root.appendingPathComponent("gone.txt"))
        try write("windows.txt", Data("first\r\nSECOND\r\nthird\r\nfourth\r\n".utf8))
        try write("gbk.txt", Data([0xB9, 0xBA, 0xCE, 0xEF, 0xB3, 0xB5, 0x0A, 0xCA, 0xD5, 0xD2, 0xF8, 0x0A] + Array("end".utf8)))
        try write("logo.bin", binary(90))
        try write("fresh.txt", Data("brand new\r\nno last line break".utf8))
    }

    func testACommitGoesIntoACloneWhole() async throws {
        let byMail = try clone("by mail"), byDiff = try clone("by diff")
        try changeEverything()
        let hash = try commit("Change it all: 改一遍")
        let made = try await PatchFile.commits([hash], in: repo)
        XCTAssertEqual([made.count, made.leftOut], [1, 0])
        let text = String(decoding: made.data, as: UTF8.self)
        XCTAssertTrue(text.contains("rename from old name.txt") && text.contains("GIT binary patch"), text)
        XCTAssertNotNil(made.data.range(of: Data("+SECOND\r\n".utf8)), "line endings are the file's own")
        XCTAssertNotNil(made.data.range(of: Data([0xCA, 0xD5, 0xD2, 0xF8])), "so are its bytes")
        let file = try patch(made.data)
        // Git takes the CR off the lines of a mail unless told not to.
        try git(byMail, "am", "-q", "--keep-cr", file)
        XCTAssertEqual(try tree(byMail), try tree(root))
        XCTAssertEqual(try git(byMail, "log", "-1", "--format=%an <%ae> %s"), "Test Author <test@example.com> Change it all: 改一遍")
        try git(byDiff, "apply", "--index", file)
        XCTAssertEqual(try git(byDiff, "write-tree"), try tree(root))
    }

    func testSeveralCommitsGoInOldestFirstWithoutMergesAndEmptyOnes() async throws {
        let byMail = try clone("by mail"), byDiff = try clone("by diff")
        try write("cart.py", Data("one\ntwo\nthree\nfour\n".utf8))
        let first = try commit("First")
        try git(root, "switch", "-q", "-c", "side", "HEAD~1")
        try write("side.txt", Data("side\n".utf8))
        let side = try commit("Beside it")
        try git(root, "switch", "-q", "main")
        try git(root, "merge", "-q", "--no-edit", "side")
        let merge = try git(root, "rev-parse", "HEAD")
        let empty = try commit("Nothing at all")
        try write("cart.py", Data("one\ntwo\nthree\nfour\nfive\n".utf8))
        let last = try commit("Last")
        let made = try await PatchFile.commits([last, empty, merge, side, first], in: repo)
        XCTAssertEqual([made.count, made.leftOut], [3, 2])
        let subjects = String(decoding: made.data, as: UTF8.self).components(separatedBy: "\n").filter { $0.hasPrefix("Subject: ") }
        XCTAssertEqual(subjects, ["Subject: [PATCH 1/3] First", "Subject: [PATCH 2/3] Beside it", "Subject: [PATCH 3/3] Last"])
        let file = try patch(made.data)
        try git(byMail, "am", "-q", file)
        XCTAssertEqual(try tree(byMail), try tree(root))
        XCTAssertEqual(try git(byMail, "log", "--format=%s"), "Last\nBeside it\nFirst\nStart the shop")
        try git(byDiff, "apply", "--index", file)
        XCTAssertEqual(try git(byDiff, "write-tree"), try tree(root))
        // One of them picked with one that has no patch, and those that have none alone.
        let one = try await PatchFile.commits([last, merge], in: repo)
        XCTAssertEqual([one.count, one.leftOut], [1, 1])
        XCTAssertTrue(String(decoding: one.data, as: UTF8.self).contains("Subject: [PATCH] Last\n"))
        let none = try await PatchFile.commits([empty, merge], in: repo)
        XCTAssertEqual(none, PatchFile.Commits(leftOut: 2))
    }

    func testTheFirstCommitGoesIntoAnEmptyRepository() async throws {
        let made = try await PatchFile.commits([try git(root, "rev-parse", "HEAD")], in: repo)
        XCTAssertEqual(made.count, 1)
        let to = folder.appendingPathComponent("empty")
        try FileManager.default.createDirectory(at: to, withIntermediateDirectories: true)
        try git(to, "init", "-q")
        try git(to, "am", "-q", "--keep-cr", try patch(made.data))
        XCTAssertEqual(try tree(to), try tree(root))
    }

    func testLocalChangesGoIntoACloneAndTheIndexStaysAsItIs() async throws {
        let copy = try clone("clone")
        try changeEverything()
        // Part of it staged, and one file further changed since: the patch has what is on disk.
        try git(root, "add", "-A")
        try git(root, "reset", "-q", "--", "fresh.txt")
        try write("cart.py", Data("one\nTWO\nthree\nfour\nfive".utf8))
        let changes = try await Git.status(in: repo).changes
        XCTAssertTrue(changes.contains { $0.kind == .untracked } && changes.contains { $0.kind == .renamed })
        let index = root.appendingPathComponent(".git/index")
        let before = try Data(contentsOf: index)
        let data = try await PatchFile.changes(changes, in: repo)
        XCTAssertTrue(try Data(contentsOf: index) == before, "the user's index was touched")
        try git(copy, "apply", "--index", try patch(data))
        let applied = try git(copy, "write-tree")
        try commit("For its tree")
        XCTAssertEqual(applied, try tree(root))
    }

    func testLocalChangesAreOnlyThosePicked() async throws {
        let copy = try clone("clone")
        try changeEverything()
        let picked = try await Git.status(in: repo).changes.filter { ["fresh.txt", "windows.txt"].contains($0.path) }
        XCTAssertEqual(picked.count, 2)
        try git(copy, "apply", try patch(try await PatchFile.changes(picked, in: repo)))
        XCTAssertEqual(try git(copy, "status", "--porcelain"), " M windows.txt\n?? fresh.txt")
        for name in ["fresh.txt", "windows.txt"] {
            XCTAssertEqual(try Data(contentsOf: copy.appendingPathComponent(name)), try Data(contentsOf: root.appendingPathComponent(name)), name)
        }
        // A file with conflicts has nothing but its markers: it is left out.
        var clash = picked[0]
        clash.kind = .conflicted
        let nothing = try await PatchFile.changes([clash], in: repo)
        XCTAssertEqual(nothing, Data())
    }

    func testAPatchIsNamedAfterTheCommit() {
        XCTAssertEqual(PatchFile.fileName("Tidy the shop"), "Tidy-the-shop.patch")
        XCTAssertEqual(PatchFile.fileName("fix(cart): add / remove  \"items\"?"), "fix(cart)-add-remove-items.patch")
        XCTAssertEqual(PatchFile.fileName("修复购物车 合计"), "修复购物车-合计.patch")
        XCTAssertEqual(PatchFile.fileName("..."), "changes.patch")
        XCTAssertEqual(PatchFile.fileName(String(repeating: "long ", count: 40)).count, 59 + ".patch".count)
    }
}

/// The same, on a repository on another computer (#13), with a local shell standing in for ssh as in `SSHTests`.
final class RemotePatchFileTests: PatchFileTests {
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    fileprivate override var repo: URL { .ssh(SSHTarget(user: "test", host: "stand-in"), path: root.path) }

    override func setUpWithError() throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        try super.setUpWithError()
    }

    override func tearDownWithError() throws {
        try super.tearDownWithError()
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }
}
