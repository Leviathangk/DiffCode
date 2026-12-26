import XCTest
@testable import DifKit

final class GitProcessTests: XCTestCase {
    /// Settings → Network proxy (#66) reaches git as http.proxy; empty, nothing is added.
    func testGitGoesThroughTheProxySet() async throws {
        XCTAssertEqual(Git.proxyArguments(nil), [])
        XCTAssertEqual(Git.proxyArguments("socks5://127.0.0.1:1080"), ["-c", "http.proxy=socks5://127.0.0.1:1080"])
        let repo = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: repo) }
        _ = try await Git.run(["init", "-q", "-b", "main"], in: repo)
        Git.proxy = "  http://127.0.0.1:7890 "
        defer { Git.proxy = nil }
        let seen = try await Git.run(["config", "--get", "http.proxy"], in: repo)
        XCTAssertEqual(String(decoding: seen, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines), "http://127.0.0.1:7890")
        // A fetch also gets an ssh relaying through it (SSH remotes); one that has its own ssh keeps it.
        let app = "/Applications/DiffCode.app/Contents/MacOS/DiffCode"
        let fetch = Git.proxyArguments("socks5://127.0.0.1:1080", command: ["fetch", "--prune"], in: repo, environment: [:], relay: app)
        XCTAssertEqual(fetch.last, "core.sshCommand=ssh -o \"ProxyCommand='\(app)' --proxy-relay %h %p\"")
        XCTAssertEqual(Git.proxyArguments("socks5://127.0.0.1:1080", command: ["status"], in: repo, relay: app).count, 2)
        XCTAssertEqual(Git.proxyArguments("http://p:8", command: ["fetch"], in: repo, environment: ["GIT_SSH_COMMAND": "ssh -i k"], relay: app).count, 2)
        _ = try await Git.run(["config", "core.sshCommand", "ssh -i deploy_key"], in: repo)
        XCTAssertEqual(Git.proxyArguments("http://p:8", command: ["push"], in: repo, relay: app).count, 2)
        Git.proxy = " "
        XCTAssertNil(Git.proxy)
    }

    func testProxyAddressesReadAsGitReadsThem() {
        XCTAssertEqual(ProxyRelay.parse("http://127.0.0.1:7890"), .init(kind: .http, host: "127.0.0.1", port: 7890))
        XCTAssertEqual(ProxyRelay.parse("127.0.0.1:7890")?.kind, .http)
        XCTAssertEqual(ProxyRelay.parse("socks5h://ann:p%40ss@proxy.lan:1086/"),
                       .init(kind: .socks5, host: "proxy.lan", port: 1086, user: "ann", password: "p@ss"))
        XCTAssertEqual(ProxyRelay.parse("socks4://proxy.lan")?.port, 1080)
        XCTAssertEqual(ProxyRelay.parse("http://[::1]:8080")?.host, "::1")
        XCTAssertNil(ProxyRelay.parse("ftp://proxy.lan:21"))
        XCTAssertNil(ProxyRelay.parse("http://"))
        XCTAssertEqual(ProxyRelay.withoutPassword("http://ann:secret@proxy.lan:8080"), "http://proxy.lan:8080")
        XCTAssertTrue(Git.reachesRemote(["-c", "core.quotepath=false", "push", "origin"]))
        XCTAssertFalse(Git.reachesRemote(["-c", "remote.origin.url=x", "log"]))
        // A path git's shell, ssh's expansion and ssh's shell would each read something into.
        XCTAssertEqual(ProxyRelay.sshCommand(relay: "/opt/a$b/50%/it's/DiffCode"),
                       "ssh -o \"ProxyCommand='/opt/a\\$b/50%%/it'\\\\''s/DiffCode' --proxy-relay %h %p\"")
    }

    /// A proxy on this Mac that answers CONNECT with HTTP/1.1 (as Clash and Surge do), then echoes: the relay gets
    /// through it, sending what a proxy expects.
    func testRelaysThroughAnHTTPProxyThatAnswersHTTP11() throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        defer { close(listener) }
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        withUnsafeMutablePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { p in
            XCTAssertEqual(Darwin.bind(listener, p, size), 0)
            XCTAssertEqual(getsockname(listener, p, &size), 0)
        } }
        XCTAssertEqual(Darwin.listen(listener, 1), 0)
        let port = UInt16(bigEndian: address.sin_port)
        let head = LockedBox<String>("")
        let served = expectation(description: "served")
        Thread.detachNewThread {
            let c = Darwin.accept(listener, nil, nil)
            var text: [UInt8] = []
            var byte: UInt8 = 0
            while !(text.suffix(4) == [13, 10, 13, 10]), read(c, &byte, 1) == 1 { text.append(byte) }
            head.value = String(decoding: text, as: UTF8.self)
            let reply = Array("HTTP/1.1 200 Connection established\r\nProxy-Agent: test\r\n\r\n".utf8)
            _ = reply.withUnsafeBytes { write(c, $0.baseAddress, $0.count) }
            var buffer = [UInt8](repeating: 0, count: 64)
            let n = read(c, &buffer, buffer.count)
            if n > 0 { _ = write(c, buffer, n) }
            close(c)
            served.fulfill()
        }
        let fd = try ProxyRelay.open(proxy: "http://ann:p%40ss@127.0.0.1:\(port)", host: "github.com", port: 22)
        defer { close(fd) }
        let hello = Array("SSH-2.0-test\r\n".utf8)
        _ = hello.withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
        var back = [UInt8](repeating: 0, count: hello.count)
        XCTAssertEqual(read(fd, &back, back.count), hello.count)
        XCTAssertEqual(back, hello)
        wait(for: [served], timeout: 5)
        XCTAssertTrue(head.value.hasPrefix("CONNECT github.com:22 HTTP/1.1\r\n"), head.value)
        XCTAssertTrue(head.value.contains("Proxy-Authorization: Basic \(Data("ann:p@ss".utf8).base64EncodedString())\r\n"), head.value)
    }

    /// SOCKS4a: the name goes to the proxy, after an address that says so.
    func testAsksASOCKS4ProxyByName() throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        defer { close(listener) }
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        withUnsafeMutablePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { p in
            XCTAssertEqual(Darwin.bind(listener, p, size), 0)
            XCTAssertEqual(getsockname(listener, p, &size), 0)
        } }
        XCTAssertEqual(Darwin.listen(listener, 1), 0)
        let port = UInt16(bigEndian: address.sin_port)
        let expected: [UInt8] = [4, 1, 0, 22, 0, 0, 0, 1] + Array("ann".utf8) + [0] + Array("github.com".utf8) + [0]
        let asked = LockedBox<[UInt8]>([])
        let served = expectation(description: "served")
        Thread.detachNewThread {
            let c = Darwin.accept(listener, nil, nil)
            var buffer = [UInt8](repeating: 0, count: 256), got: [UInt8] = []
            while got.count < expected.count {
                let n = read(c, &buffer, buffer.count)
                if n <= 0 { break }
                got += buffer.prefix(n)
            }
            asked.value = got
            let reply: [UInt8] = [0, 0x5A, 0, 0, 0, 0, 0, 0]
            _ = write(c, reply, reply.count)
            close(c)
            served.fulfill()
        }
        close(try ProxyRelay.open(proxy: "socks4://ann@127.0.0.1:\(port)", host: "github.com", port: 22))
        wait(for: [served], timeout: 5)
        XCTAssertEqual(asked.value, expected)
    }

    func testConcurrentRepositoryRefreshesComplete() async throws {
        let repo = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: repo) }
        _ = try await Git.run(["init", "-q", "-b", "main"], in: repo)

        let completed = expectation(description: "All repository refreshes finish")
        completed.expectedFulfillmentCount = 96
        let tasks = (0..<completed.expectedFulfillmentCount).map { _ in
            Task {
                do {
                    let status = try await Git.status(in: repo)
                    XCTAssertEqual(status.branch, "main")
                } catch {
                    XCTFail("Git status failed: \(error)")
                }
                completed.fulfill()
            }
        }
        await fulfillment(of: [completed], timeout: 15)
        tasks.forEach { $0.cancel() }
    }
}

/// A value two threads of a test share.
final class LockedBox<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: T
    init(_ value: T) { stored = value }
    var value: T {
        get { lock.lock(); defer { lock.unlock() }; return stored }
        set { lock.lock(); stored = newValue; lock.unlock() }
    }
}
