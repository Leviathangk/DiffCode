import XCTest
@testable import DifKit

/// Changing files on other computers (#13): writing in place over what was last read, in the order asked, editing
/// a file there, and the ignore files. A local shell stands in for ssh, as in `SSHTests`.
final class RemoteEditingTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default
    private let target = SSHTarget(user: "test", host: "stand-in")
    private static var savedLauncher: (@Sendable (SSHTarget, String) -> (executable: String, arguments: [String]))?

    override func setUp() async throws {
        if Self.savedLauncher == nil { Self.savedLauncher = SSH.launcher }
        SSH.launcher = { _, _ in ("/bin/sh", ["-c", "exec /bin/sh"]) }
        let made = fm.temporaryDirectory.appendingPathComponent("dif-remote-edit-tests-\(UUID().uuidString)")
        try fm.createDirectory(at: made, withIntermediateDirectories: true)
        root = URL(fileURLWithPath: made.path.withCString { String(cString: realpath($0, nil)) })
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
        if let saved = Self.savedLauncher { SSH.launcher = saved }
    }

    private var remote: URL { .ssh(target, path: root.path) }

    private func write(_ path: String, _ text: String) throws {
        let url = root.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func read(_ path: String) -> String? {
        (try? Data(contentsOf: root.appendingPathComponent(path))).map { String(decoding: $0, as: UTF8.self) }
    }

    private func git(_ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Git.executable)
        process.arguments = arguments
        process.currentDirectoryURL = root
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitToEnd()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
    }

    /// What this Mac's `cksum` prints for `data`.
    private func systemChecksum(_ data: Data) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/cksum")
        let input = Pipe(), output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        try process.run()
        input.fileHandleForWriting.write(data)
        try input.fileHandleForWriting.close()
        let printed = output.fileHandleForReading.readDataToEndOfFile()
        process.waitToEnd()
        return String(decoding: printed, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    // MARK: cksum

    func testTheChecksumIsWhatCksumPrints() throws {
        var generator = SystemRandomNumberGenerator()
        var samples: [Data] = [Data(), Data([0]), Data("a".utf8), Data("hello\n".utf8), Data(repeating: 0xFF, count: 255),
                               Data(repeating: 7, count: 256), Data(repeating: 1, count: 65_536), Data(repeating: 2, count: 70_000)]
        for size in [3, 100, 4097, 300_000] {
            samples.append(Data((0..<size).map { _ in UInt8.random(in: 0...255, using: &generator) }))
        }
        for data in samples {
            XCTAssertEqual(TextCodec.posixChecksum(data), try systemChecksum(data), "\(data.count) bytes")
        }
    }

    // MARK: Writing there

    func testAWriteThereGoesAheadOnlyOverWhatWasExpected() async throws {
        try write("a.txt", "one\n")
        let url = remote.appendingPathComponent("a.txt")
        let first = await HostFiles.write(Data("two, longer\n".utf8), to: url, expecting: .checksum(TextCodec.posixChecksum(Data("one\n".utf8))))
        XCTAssertEqual(first, .written)
        XCTAssertEqual(read("a.txt"), "two, longer\n")
        // Shorter: cut to length.
        let shorter = await HostFiles.write(Data("3\n".utf8), to: url, expecting: .checksum(TextCodec.posixChecksum(Data("two, longer\n".utf8))))
        XCTAssertEqual(shorter, .written)
        XCTAssertEqual(read("a.txt"), "3\n")

        // Changed meanwhile: nothing is written, and what is there comes back.
        let stale = await HostFiles.write(Data("mine\n".utf8), to: url, expecting: .checksum(TextCodec.posixChecksum(Data("one\n".utf8))))
        XCTAssertEqual(stale, .changed(Data("3\n".utf8)))
        XCTAssertEqual(read("a.txt"), "3\n")

        let gone = await HostFiles.write(Data("x".utf8), to: remote.appendingPathComponent("missing.txt"), expecting: .checksum("1 1"))
        XCTAssertEqual(gone, .gone)
        XCTAssertNil(read("missing.txt"))

        let new = await HostFiles.write(Data("new\n".utf8), to: remote.appendingPathComponent("deep/er/new.txt"), expecting: .absent)
        XCTAssertEqual(new, .written)
        XCTAssertEqual(read("deep/er/new.txt"), "new\n")
        let notNew = await HostFiles.write(Data("again\n".utf8), to: remote.appendingPathComponent("deep/er/new.txt"), expecting: .absent)
        XCTAssertEqual(notNew, .changed(Data("new\n".utf8)))

        let empty = await HostFiles.write(Data(), to: url, expecting: .anything)
        XCTAssertEqual(empty, .written)
        XCTAssertEqual(read("a.txt"), "")

        let folder = await HostFiles.write(Data("x".utf8), to: remote.appendingPathComponent("deep"), expecting: .anything)
        guard case .failed = folder else { return XCTFail("a folder was written: \(folder)") }
    }

    func testAWriteThereKeepsPermissionsAndLinks() async throws {
        try write("run.sh", "#!/bin/sh\necho one\n")
        try fm.setAttributes([.posixPermissions: 0o750], ofItemAtPath: root.appendingPathComponent("run.sh").path)
        try fm.createSymbolicLink(atPath: root.appendingPathComponent("alias.sh").path, withDestinationPath: "run.sh")
        let through = await HostFiles.write(Data("#!/bin/sh\necho two\n".utf8), to: remote.appendingPathComponent("alias.sh"), expecting: .anything)
        XCTAssertEqual(through, .written)
        XCTAssertEqual(read("run.sh"), "#!/bin/sh\necho two\n")
        XCTAssertEqual(try fm.destinationOfSymbolicLink(atPath: root.appendingPathComponent("alias.sh").path), "run.sh")
        let mode = try fm.attributesOfItem(atPath: root.appendingPathComponent("run.sh").path)[.posixPermissions] as? Int
        XCTAssertEqual(mode, 0o750)
    }

    func testWhatIsAskedAfterAWriteSeesIt() async throws {
        try write("a.txt", "0\n")
        let url = remote.appendingPathComponent("a.txt")
        // Written one after another without waiting, as typing is saved; each read asked next sees the write before it.
        var expected = TextCodec.posixChecksum(Data("0\n".utf8))
        var writes: [Task<HostFiles.WriteOutcome, Never>] = []
        for step in 1...20 {
            let data = Data(String(repeating: "\(step)\n", count: step).utf8)
            writes.append(HostFiles.startWrite(data, to: url, expecting: .checksum(expected)))
            expected = TextCodec.posixChecksum(data)
            if step % 5 == 0 {
                let seen = await HostFiles.read(url)
                XCTAssertEqual(seen, data, "after write \(step)")
            }
        }
        for write in writes {
            let outcome = await write.value
            XCTAssertEqual(outcome, .written)
        }
        let status = try await Git.runString(["status", "--porcelain"], in: remote)
        XCTAssertEqual(status, "?? a.txt\n")
    }

    // MARK: Editing a file there

    func testAFileThereCanBeEditedUnlessItIsALink() async throws {
        try write("a.txt", "one\n")
        try git("add", "-A")
        try git("commit", "-q", "-m", "Initial import")
        try write("a.txt", "one\ntwo\n")
        try fm.createSymbolicLink(atPath: root.appendingPathComponent("link.txt").path, withDestinationPath: "a.txt")

        let doc = await DiffLoader.load(DiffRequest(root: remote, path: "a.txt", oldPath: nil, kind: .modified, source: .worktree(base: "HEAD")))
        let info = try XCTUnwrap(doc.editing)
        XCTAssertNil(info.readOnlyReason)
        XCTAssertEqual(info.checksum, TextCodec.posixChecksum(Data("one\ntwo\n".utf8)))
        XCTAssertEqual(info.base, Data("one\n".utf8))

        let link = await DiffLoader.load(DiffRequest(root: remote, path: "link.txt", oldPath: nil, kind: .untracked, source: .worktree(base: "HEAD")))
        XCTAssertNotNil(link.editing?.readOnlyReason, "a link stays read-only")

        // The session keeps what the file there is known to hold, and takes it back when a write is refused.
        let session = try XCTUnwrap(EditorSession(document: doc, root: remote, path: "a.txt", ignoreWhitespace: false))
        XCTAssertEqual(session.diskChecksum, info.checksum)
        let end = TextPosition(row: 1, column: 3)
        session.replace(from: end, to: end, with: "!", kind: .typing, selection: (end, end))
        let typed = try XCTUnwrap(session.encoded())
        let (expected, number, typing) = session.beginRemoteWrite(typed)
        XCTAssertEqual(expected, info.checksum)
        XCTAssertEqual(number, 1)
        XCTAssertNotNil(typing)
        XCTAssertFalse(session.isDirty, "counted as written once sent")
        XCTAssertEqual(session.diskChecksum, TextCodec.posixChecksum(typed))
        session.remoteWritesFailed()
        XCTAssertTrue(session.isDirty)
        XCTAssertEqual(session.diskChecksum, info.checksum, "back to what the file holds")

        let (again, _, _) = session.beginRemoteWrite(typed)
        let outcome = await HostFiles.write(typed, to: remote.appendingPathComponent("a.txt"), expecting: .checksum(again))
        XCTAssertEqual(outcome, .written)
        session.remoteWriteConfirmed(typed)
        XCTAssertEqual(session.confirmed?.checksum, TextCodec.posixChecksum(typed))
        XCTAssertEqual(read("a.txt"), "one\ntwo!\n")
    }

    // MARK: Ignore files there

    func testIgnoreFilesThereAreAddedToAndGivenBack() async throws {
        try write(".gitignore", "*.log\n")
        try write("tmp/x.txt", "x\n")
        try write("cache/y.txt", "y\n")
        let gitignore = remote.appendingPathComponent(".gitignore")
        let added = try await WorkingTree.addIgnorePatterns(["/tmp/"], to: gitignore, in: remote)
        let record = try XCTUnwrap(added)
        defer { record.discard() }
        XCTAssertEqual(read(".gitignore"), "*.log\n/tmp/\n")
        let none = try await WorkingTree.addIgnorePatterns(["/tmp/"], to: gitignore, in: remote)
        XCTAssertNil(none, "already there")

        let exclude = try await WorkingTree.excludeFile(in: remote)
        XCTAssertTrue(exclude.isSSH)
        XCTAssertEqual(exclude.path, root.appendingPathComponent(".git/info/exclude").path)
        let excluded = try await WorkingTree.addIgnorePatterns(["/cache/"], to: exclude, in: remote)
        let second = try XCTUnwrap(excluded)
        defer { second.discard() }
        let status = try await Git.runString(["status", "--porcelain"], in: remote)
        XCTAssertEqual(status, "?? .gitignore\n")

        let undone = await WorkingTree.undo(record)
        XCTAssertEqual(undone.skipped, 0)
        XCTAssertEqual(read(".gitignore"), "*.log\n")
        let back = await WorkingTree.undo(second)
        XCTAssertEqual(back.skipped, 0)
        XCTAssertFalse(read(".git/info/exclude")?.contains("/cache/") ?? false)
    }
}
