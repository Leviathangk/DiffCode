import XCTest
@testable import DifKit

/// Against a real ssh server, when one is named: `DIF_SSH_TEST_HOST` (an ssh destination whose login works without a
/// prompt) and optionally `DIF_SSH_CONFIG` (an ssh configuration for it). Skipped otherwise.
final class SSHServerTests: XCTestCase {
    private var host: SSHTarget!

    override func setUpWithError() throws {
        guard let name = ProcessInfo.processInfo.environment["DIF_SSH_TEST_HOST"], let target = SSHTarget(parsing: name) else {
            throw XCTSkip("DIF_SSH_TEST_HOST names no ssh server")
        }
        host = target
    }

    func testARepositoryThereIsReadThroughTheRealSsh() async throws {
        let folder = "/tmp/diffcode-ssh-server-test-\(UUID().uuidString.prefix(8))"
        let setup = """
        set -e; mkdir -p \(folder); cd \(folder); git init -q -b main; git config user.name 'Test Author'
        git config user.email test@example.com; git config commit.gpgsign false
        printf 'one\\n' > a.txt; git add a.txt; git commit -q -m 'Initial import'; printf 'one\\ntwo\\n' > a.txt; printf 'x\\ny\\n' > new.txt
        """
        let made = try await SSH.run(setup, on: host)
        XCTAssertEqual(made.status, 0, made.errorText)
        defer { Task { _ = try? await SSH.run("rm -rf \(folder)", on: self.host) } }

        let remote = URL.ssh(host, path: folder)
        let top = await Git.repositoryRoot(for: remote)
        XCTAssertNotNil(top)
        let gitDirectory = await Git.gitDirectory(in: remote)
        let status = try await Git.status(in: remote, gitDirectory: gitDirectory)
        let byPath = Dictionary(uniqueKeysWithValues: status.changes.map { ($0.path, $0) })
        XCTAssertEqual(byPath["a.txt"]?.additions, 1)
        XCTAssertEqual(byPath["new.txt"]?.additions, 2)

        // A commit of one file, as the Commit button makes it: scratch files there, the index left as it was.
        let change = try XCTUnwrap(byPath["a.txt"])
        let result = try await WorkingTree.commit(message: "Second line", changes: [change], in: top ?? remote)
        XCTAssertEqual(result.fileCount, 1)
        let after = try await Git.status(in: remote, gitDirectory: gitDirectory)
        XCTAssertEqual(after.changes.map(\.path), ["new.txt"])
        let log = try await Git.runString(["log", "--format=%s"], in: remote)
        XCTAssertEqual(log, "Second line\nInitial import\n")

        let doc = await DiffLoader.load(DiffRequest(root: remote, path: "new.txt", oldPath: nil, kind: .untracked,
                                                    source: .worktree(base: "HEAD")))
        XCTAssertEqual(doc.right.lines, ["x", "y"])
        XCTAssertNotNil(doc.editing?.readOnlyReason, "files there are read-only for now")
    }

    /// `DIF_SSH_TEST_UNKNOWN_HOST`: a destination whose key is not in known_hosts; `DIF_SSH_TEST_REFUSED_HOST`: one that
    /// refuses the key offered.
    func testAnUnknownHostAndARefusedKeySayWhatToDo() async throws {
        let env = ProcessInfo.processInfo.environment
        guard let unknown = env["DIF_SSH_TEST_UNKNOWN_HOST"].flatMap(SSHTarget.init(parsing:)),
              let refused = env["DIF_SSH_TEST_REFUSED_HOST"].flatMap(SSHTarget.init(parsing:)) else {
            throw XCTSkip("no hosts named for the failures")
        }
        for (target, kind) in [(unknown, SSHError.Kind.hostKey), (refused, .authentication)] {
            SSH.retry(target)
            do {
                _ = try await SSH.run("true", on: target)
                XCTFail("\(target.label) let us in")
            } catch let error as SSHError {
                XCTAssertEqual(error.kind, kind, error.detail)
            }
        }
    }
}
