import XCTest
@testable import DifKit

/// A remote's address switched between SSH and HTTPS (#205). The addresses are the same as in the Rust crate's tests.
final class RemoteAddressTests: XCTestCase {
    private func thereAndBack(_ https: String, _ ssh: String, line: UInt = #line) {
        XCTAssertEqual(RemoteAddress.other(https), .init(url: ssh, isSSH: true), line: line)
        XCTAssertEqual(RemoteAddress.other(ssh), .init(url: https, isSSH: false), line: line)
    }

    func testAnAddressIsWrittenTheOtherWayAndBack() {
        thereAndBack("https://github.com/owner/repo.git", "git@github.com:owner/repo.git")
        thereAndBack("https://gitee.com/owner/repo", "git@gitee.com:owner/repo")
        thereAndBack("https://gitlab.example.com/group/sub/repo.git", "git@gitlab.example.com:group/sub/repo.git")
        thereAndBack("https://dev.azure.com/owner/My%20Project/_git/repo", "git@ssh.dev.azure.com:v3/owner/My%20Project/repo")

        let to = { (url: String) in RemoteAddress.other(url)?.url }
        // What only one way in needs is left behind: a password, a port, a way around a firewall.
        XCTAssertEqual(to("https://me:secret@GitHub.com:443/owner/repo.git/"), "git@github.com:owner/repo.git")
        XCTAssertEqual(to("http://git.example.com/owner/repo.git"), "git@git.example.com:owner/repo.git")
        XCTAssertEqual(to("ssh://git@github.com:22/owner/repo.git"), "https://github.com/owner/repo.git")
        XCTAssertEqual(to("ssh://git@ssh.github.com:443/owner/repo.git"), "https://github.com/owner/repo.git")
        XCTAssertEqual(to("org-12@github.com:owner/repo.git"), "https://github.com/owner/repo.git")
        XCTAssertEqual(to("https://dev.azure.com/owner/_git/repo"), "git@ssh.dev.azure.com:v3/owner/repo/repo")
    }

    func testAnAddressThatMayNotBeTheSameTheOtherWayHasNone() {
        for url in [
            "", "origin", "/srv/git/repo.git", "../repo.git", "file:///srv/git/repo.git", "C:\\work\\repo", "C:/work/repo", "git://github.com/owner/repo.git",
            "me@server:projects/repo.git", "git@server:/srv/git/repo.git", "git@server:~/git/repo.git", "ssh://git@server/~me/repo.git", "git@github.com:repo.git",
            "https://git.example.com:8443/owner/repo.git", "ssh://git@git.example.com:7999/owner/repo.git", "https://git.example.com/scm/owner/repo.git",
            "https://owner.visualstudio.com/project/_git/repo", "https://git-codecommit.us-east-1.amazonaws.com/v1/repos/repo", "https://dev.azure.com/owner/repo",
            "git@-oProxyCommand=x:owner/repo.git", "git@a b:owner/repo.git", "https://github.com/owner/../repo.git", "https://github.com/owner/repo?x=1",
        ] {
            XCTAssertNil(RemoteAddress.other(url), url)
        }
    }

    func testANameOfTheSSHConfigurationGivesWayToTheRealOne() {
        let configured = ["github-work": "github.com", "github.com-work": "github.com", "work.example": "github.com", "proxied": "ssh.github.com",
                          "git.example.com": "10.0.0.5"]
        let to = { (url: String) in RemoteAddress.other(url) { configured[$0] ?? $0 }?.url }
        for host in ["github-work", "github.com-work", "work.example", "proxied"] {
            XCTAssertEqual(to("git@\(host):owner/repo.git"), "https://github.com/owner/repo.git", host)
        }
        XCTAssertEqual(to("git@git.example.com:owner/repo.git"), "https://git.example.com/owner/repo.git", "no certificate is for the number")
        XCTAssertEqual(to("git@gitserver:owner/repo.git"), "https://gitserver/owner/repo.git")
        XCTAssertEqual(RemoteAddress.sshHost("git@github-work:owner/repo.git"), "github-work")
        XCTAssertNil(RemoteAddress.sshHost("https://github.com/owner/repo.git"))
        XCTAssertEqual(Git.sshHostName(inConfiguration: "user git\nhostname github.com\nport 22\n"), "github.com")
        XCTAssertNil(Git.sshHostName(inConfiguration: "ssh: unknown option\n"))
    }

    // MARK: The dialog

    @MainActor
    func testTheListSwitchesAnAddressAndBack() async throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).resolvingSymlinksInPath().appendingPathComponent("dif-address-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        _ = try await Git.run(["init", "-q", "-b", "main"], in: root)
        try await Git.addRemote("origin", url: "https://github.com/owner/repo.git", in: root)
        try await Git.addRemote("disk", url: "/srv/git/repo.git", in: root)
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: false))
        let project = Project(url: root)
        defer {
            project.stopWatching()
            store.closeDown()
        }
        store.projects = [project]
        store.select(project)
        store.manageRemotes()
        try await waitUntil { store.dialog?.tag == AppStore.remotesDialogTag }
        XCTAssertEqual(store.dialog?.items.map { item in item.actions.map { $0.symbol } }, [["arrow.left.arrow.right", "pencil", "minus.circle"], ["pencil", "minus.circle"]])
        XCTAssertEqual(store.dialog?.items.first?.actions.first?.help, "Switch to SSH")

        func url() async throws -> String? { try await Git.remoteList(in: root).first?.url }
        store.dialog?.onItemAction(0, 0)
        try await waitUntil { store.dialog?.items.first?.actions.first?.help == "Switch to HTTPS" }
        var now = try await url()
        XCTAssertEqual(now, "git@github.com:owner/repo.git")
        XCTAssertEqual(store.toast, "Changed the URL of origin")
        store.toastAction?.handler()
        try await waitUntil { store.dialog?.items.first?.actions.first?.help == "Switch to SSH" }
        now = try await url()
        XCTAssertEqual(now, "https://github.com/owner/repo.git")

        // The buttons beside it are still what they were.
        store.dialog?.onItemAction(0, 1)
        XCTAssertEqual(store.dialog?.title, "Edit remote “origin”")
        store.manageRemotes()
        try await waitUntil { store.dialog?.tag == AppStore.remotesDialogTag }
        store.dialog?.onItemAction(1, 0)
        XCTAssertEqual(store.dialog?.title, "Edit remote “disk”")
    }

    @MainActor
    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<1000 where !condition() { try await Task.sleep(nanoseconds: 20_000_000) }
        XCTAssertTrue(condition())
    }
}
