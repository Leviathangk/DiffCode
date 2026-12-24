import XCTest
@testable import DifKit

/// Commit messages from a service with an OpenAI-compatible API (#123): only ever a stand-in on this Mac, made-up keys,
/// and a Keychain service name of the tests' own.
final class AIEndpointTests: XCTestCase {
    private let fm = FileManager.default
    private var root: URL!

    override func tearDown() {
        if let root { try? fm.removeItem(at: root) }
        super.tearDown()
    }

    // MARK: The address

    private func url(_ address: String) -> String {
        do { return try AIEndpoint.Address(address).text } catch { return "error: \(error.localizedDescription)" }
    }

    func testTheAddressIsTheBaseTheProvidersDocumentOrTheWholeOne() {
        for (address, expected) in [
            ("https://api.deepseek.com", "https://api.deepseek.com/chat/completions"),
            ("https://api.moonshot.cn/v1", "https://api.moonshot.cn/v1/chat/completions"),
            ("https://dashscope.aliyuncs.com/compatible-mode/v1", "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"),
            ("https://openrouter.ai/api/v1", "https://openrouter.ai/api/v1/chat/completions"),
            ("https://open.bigmodel.cn/api/paas/v4/", "https://open.bigmodel.cn/api/paas/v4/chat/completions"),
            ("http://localhost:11434/v1/", "http://localhost:11434/v1/chat/completions"),
            (" https://example.com/v1/chat/completions ", "https://example.com/v1/chat/completions"),
            ("https://example.com/v1/chat/completions/", "https://example.com/v1/chat/completions"),
            ("HTTPS://API.Example.com:443/V1", "https://api.example.com/V1/chat/completions"),
            ("https://example.com:8443/v1", "https://example.com:8443/v1/chat/completions"),
            // Without a scheme: https, or http on the local network.
            ("api.deepseek.com", "https://api.deepseek.com/chat/completions"),
            ("localhost:11434/v1", "http://localhost:11434/v1/chat/completions"),
        ] {
            XCTAssertEqual(url(address), expected, address)
        }
    }

    func testPlainHTTPOnlyGoesToThisMacAndTheLocalNetwork() {
        for host in ["localhost", "127.0.0.1", "[::1]", "192.168.1.20", "10.0.0.5", "172.16.3.4", "169.254.1.1", "gpu-box", "studio.local",
                     "[fd00::5]", "[fe80::1]"] {
            XCTAssertEqual(url("http://\(host):8000/v1"), "http://\(host):8000/v1/chat/completions")
        }
        for host in ["api.deepseek.com", "8.8.8.8", "172.32.0.1", "192.169.1.1", "2130706433", "127.0.0.1.example.com", "localhost.example.com",
                     "[2001:db8::1]"] {
            XCTAssertThrowsError(try AIEndpoint.Address("http://\(host)/v1"), host)
            XCTAssertNoThrow(try AIEndpoint.Address("https://\(host)/v1"), host)
        }
    }

    func testWhatIsNotAnAddressIsRefused() {
        for address in ["", "https://", "ftp://example.com", "file:///etc/passwd", "https://exa mple.com", "https://example.com:0",
                        "https://example.com:99999", "https://example.com:x", "https://.com", "https://[::1", "https://example.com/v1\r\nX: y",
                        "https://例子.com",
                        // Where a key could hide.
                        "https://user:secret@example.com/v1", "https://example.com/v1?key=secret", "https://example.com/v1#secret"] {
            XCTAssertThrowsError(try AIEndpoint.Address(address), address)
        }
    }

    // MARK: The key

    func testAKeyBelongsToOneAddressAndNeverPrints() throws {
        func account(_ address: String) -> String? { AIEndpoint(address: address, model: "m").account }
        XCTAssertEqual(account("https://api.example.com/v1"), account("https://API.example.com:443/v2/chat/completions"))
        XCTAssertNotEqual(account("https://api.example.com/v1"), account("https://api.example.org/v1"))
        XCTAssertNotEqual(account("http://localhost:11434/v1"), account("http://localhost:8000/v1"))
        let key = try XCTUnwrap(APIKey("  sk-test-123\n"))
        XCTAssertEqual(key.text, "sk-test-123")
        var dumped = ""
        dump(key, to: &dumped)
        dump(Optional(key), to: &dumped)
        XCTAssertFalse("\(key) \(String(reflecting: key)) \(String(describing: Optional(key))) \(dumped)".contains("sk-test"), dumped)
        XCTAssertNil(APIKey(" "))
        XCTAssertNil(APIKey.problem("sk-test_1.2/3+4="))
        XCTAssertNotNil(APIKey.problem("sk-test\r\nX-Other: 1"))
        XCTAssertNotNil(APIKey.problem("密钥"))
    }

    /// The Keychain itself, under a service name nothing else has, and never asking the user for anything.
    @available(macOS, deprecated: 10.10, message: "SecKeychain's is the one way to keep a login keychain from asking")
    func testTheKeychainKeepsTheKey() throws {
        let keys = KeychainKeys(service: "DifTests.ai.\(UUID().uuidString)")
        let first = try XCTUnwrap(APIKey("sk-test-1")), second = try XCTUnwrap(APIKey("sk-test-2"))
        var asks: DarwinBoolean = true
        SecKeychainGetUserInteractionAllowed(&asks)
        SecKeychainSetUserInteractionAllowed(false)
        defer {
            for account in ["https://a", "https://b"] { try? keys.delete(account) }
            SecKeychainSetUserInteractionAllowed(asks.boolValue)
        }
        do { try keys.save(first, for: "https://a") } catch {
            throw XCTSkip("no keychain to write to here: \(error.localizedDescription)")
        }
        XCTAssertEqual(try keys.read("https://a"), first)
        try keys.save(second, for: "https://a")
        XCTAssertEqual(try keys.read("https://a"), second)
        XCTAssertNil(try keys.read("https://b"))
        try keys.delete("https://a")
        XCTAssertNil(try keys.read("https://a"))
        XCTAssertNoThrow(try keys.delete("https://a"), "nothing to delete is fine")
    }

    /// Tests and bare builds never reach the user's Keychain.
    func testOnlyTheAppItselfUsesTheKeychain() {
        XCTAssertTrue(KeychainKeys.standard is MemoryKeys)
    }

    // MARK: The request and the answer

    func testTheRequestHoldsTheModelAndThePromptAndNothingElse() throws {
        let prompt = "Write \"a\" message.\n\t\\ 提交 \u{1} a/b"
        let data = try AIEndpoint.body(model: "deepseek-flash", prompt: prompt)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? NSDictionary)
        XCTAssertEqual(sent, ["model": "deepseek-flash", "messages": [["role": "user", "content": prompt]], "stream": false] as NSDictionary)
    }

    private let endpoint = AIEndpoint(address: "https://api.example.com/v1", model: "small-1")

    func testTheAnswersTextIsRead() throws {
        func read(_ body: String) throws -> String { try endpoint.read(status: 200, body: Data(body.utf8), key: nil) }
        XCTAssertEqual(try read(#"{"id":"1","choices":[{"index":0,"message":{"role":"assistant","content":"Fix \u2713 login\n\nBody"},"finish_reason":"stop"}],"usage":{}}"#),
                       "Fix ✓ login\n\nBody")
        XCTAssertEqual(try read(#"{"choices":[{"message":{"content":[{"type":"text","text":"Add "},{"type":"text","text":"search"}]}}]}"#), "Add search")
        // What a model thought first is not the message.
        XCTAssertEqual(try read(#"{"choices":[{"message":{"content":"<think>\nWhat changed?\n</think>\n\nAdd search"}}]}"#), "Add search")
        XCTAssertEqual(try read(#"{"choices":[{"message":{"reasoning_content":"Hm.","content":"Add search"}}]}"#), "Add search")
    }

    private func failure(_ status: Int, _ body: String, key: String? = nil) -> AICommand.Failure {
        do {
            let text = try endpoint.read(status: status, body: Data(body.utf8), key: key.flatMap(APIKey.init))
            return .init(message: "no failure: \(text)")
        } catch { return error as? AICommand.Failure ?? .init(message: "\(error)") }
    }

    func testErrorsReadAsWhatToDoAboutThem() {
        func has(_ failure: AICommand.Failure, _ en: String, _ zh: String, _ said: String = "", line: UInt = #line) {
            XCTAssertTrue(failure.message.contains(L(en, zh)), failure.message, line: line)
            XCTAssertEqual(failure.output, said, line: line)
        }
        // The wrong key: never the service's words, which may hold part of it.
        has(failure(401, #"{"error":{"message":"Incorrect API key provided: sk-te***123."}}"#, key: "sk-test-123"), "did not accept the key", "不接受这个密钥")
        has(failure(401, "{}"), "needs a key", "需要密钥")
        for (status, body, said) in [
            (404, #"{"error":{"message":"model 'small-1' not found","type":"not_found_error","param":null,"code":null}}"#, "model 'small-1' not found"),
            (400, #"{"error":{"message":"Model Not Exist","type":"invalid_request_error","code":"invalid_request_error"}}"#, "Model Not Exist"),
            (400, #"{"error":{"message":"The supported API model names are deepseek-flash, deepseek-v4-pro, but you passed m.","type":"invalid_request_error","code":"invalid_request_error"}}"#,
             "The supported API model names are deepseek-flash, deepseek-v4-pro, but you passed m."),
            (400, #"{"error":{"message":"small-1 is not a valid model ID","code":400}}"#, "small-1 is not a valid model ID"),
            (404, #"{"error":{"message":"No access.","code":"model_not_found"}}"#, "No access."),
            (400, #"{"error":{"code":"1211","message":"模型不存在，请检查模型代码。"}}"#, "模型不存在，请检查模型代码。"),
        ] {
            has(failure(status, body), "has no model “small-1”", "没有“small-1”这个模型", said)
        }
        // About the model, but not its name.
        has(failure(400, #"{"error":{"message":"This model's maximum context length is 8192 tokens."}}"#), "HTTP 400", "HTTP 400",
            "This model's maximum context length is 8192 tokens.")
        has(failure(404, "<html>404</html>"), "/v1", "/v1")
        has(failure(200, "<html>Sign in</html>"), "/v1", "/v1")
        has(failure(200, #"{"object":"list"}"#), "/v1", "/v1")
        has(failure(200, #"{"error":{"message":"Overloaded"}}"#), "answered with an error", "返回了错误", "Overloaded")
        has(failure(200, #"{"choices":[{"message":{"content":""},"finish_reason":"stop"}]}"#), "nothing", "空的")
        has(failure(200, #"{"choices":[{"message":{"content":"<think>So"},"finish_reason":"length"}]}"#), "length limit", "长度上限")
        has(failure(402, #"{"error":{"message":"Insufficient Balance"}}"#), "credit", "余额", "Insufficient Balance")
        has(failure(429, #"{"error":"slow down"}"#), "limiting", "限制", "slow down")
        has(failure(307, ""), "another address", "另一个地址")
        has(failure(503, #"{"message":"busy"}"#), "HTTP 503", "HTTP 503", "busy")
        // A service that repeats the key.
        has(failure(403, #"{"detail":"key sk-test-123 has no access"}"#, key: "sk-test-123"), "refused", "拒绝", "key ••• has no access")
    }

    func testWhyNoAnswerCameIsToldWithTheHost() throws {
        let away = try AIEndpoint.Address("https://api.example.com/v1"), near = try AIEndpoint.Address("http://192.168.1.20:11434/v1")
        for code in [URLError.Code.cannotFindHost, .cannotConnectToHost, .notConnectedToInternet, .timedOut, .serverCertificateUntrusted] {
            let failure = AIEndpoint.notReached(away, error: URLError(code))
            XCTAssertTrue(failure.message.contains("api.example.com") && failure.output.isEmpty, "\(code): \(failure.message)")
        }
        // macOS may keep the app from the local network; worth saying only there.
        let words = L("Local Network", "本地网络")
        XCTAssertTrue(AIEndpoint.notReached(near, error: URLError(.notConnectedToInternet)).message.contains(words))
        XCTAssertFalse(AIEndpoint.notReached(away, error: URLError(.notConnectedToInternet)).message.contains(words))
    }

    // MARK: End to end

    func testAsksAServiceAndReadsEveryAnswer() async throws {
        let service = try MockService()
        defer { service.stop() }
        let right = APIKey("sk-test-right")
        let prompt = "Write a message.\n提交 \"x\" \\ " + String(repeating: "+ line\n", count: 20_000)
        func at(_ path: String, _ model: String = "small-1") -> AIEndpoint { AIEndpoint(address: "http://127.0.0.1:\(service.port)\(path)", model: model) }

        let answer = try await at("/v1").ask(prompt, key: right)
        XCTAssertEqual(answer, "Add search ✓\n\n搜索")
        var got = try XCTUnwrap(service.received.last)
        XCTAssertEqual(got.line, "POST /v1/chat/completions HTTP/1.1")
        XCTAssertEqual(got.headers["authorization"], "Bearer sk-test-right")
        XCTAssertEqual(got.headers["content-type"], "application/json")
        XCTAssertTrue(got.headers["user-agent"]?.hasPrefix("DiffCode/") == true, got.headers["user-agent"] ?? "-")
        XCTAssertNil(got.headers["cookie"])
        let sent = try JSONSerialization.jsonObject(with: got.body) as? NSDictionary
        XCTAssertEqual(sent, ["model": "small-1", "messages": [["role": "user", "content": prompt]], "stream": false] as NSDictionary,
                       "the prompt, whole, and nothing more")

        // A service that needs no key gets no header for one.
        _ = try await at("/v1").ask("p", key: nil)
        got = try XCTUnwrap(service.received.last)
        XCTAssertNil(got.headers["authorization"])

        func failure(_ endpoint: AIEndpoint, key: APIKey?) async -> AICommand.Failure {
            do { return .init(message: "no failure: \(try await endpoint.ask("p", key: key))") } catch { return error as? AICommand.Failure ?? .init(message: "\(error)") }
        }
        let refused = await failure(at("/v1"), key: APIKey("sk-test-wrong"))
        XCTAssertTrue(refused.message.contains(L("did not accept the key", "不接受这个密钥")) && refused.output.isEmpty, refused.message)
        let unknown = await failure(at("/v1", "large-9"), key: right)
        XCTAssertTrue(unknown.message.contains("large-9"), unknown.message)
        XCTAssertEqual(unknown.output, "model not found, try pulling it first")

        // A redirect is reported, not followed.
        let before = service.received.count
        let moved = await failure(at("/moved"), key: right)
        XCTAssertTrue(moved.message.contains(L("another address", "另一个地址")), moved.message)
        XCTAssertEqual(service.received.count, before + 1)

        // Too slow, and stopped while it waits.
        do { _ = try await at("/slow").ask("p", key: right, timeout: 1); XCTFail("answered") } catch {
            XCTAssertTrue(error.localizedDescription.contains(L("too long", "太久")), error.localizedDescription)
        }
        let slow = at("/slow")
        let task = Task { try await slow.ask("p", key: right) }
        try await Task.sleep(nanoseconds: 300_000_000)
        let started = Date()
        task.cancel()
        do { _ = try await task.value; XCTFail("answered") } catch { XCTAssertTrue(error is CancellationError, "\(error)") }
        XCTAssertLessThan(Date().timeIntervalSince(started), 3)

        // Nobody there.
        service.stop()
        let nobody = await failure(at("/v1"), key: right)
        XCTAssertTrue(nobody.message.contains("127.0.0.1"), nobody.message)
    }

    /// Set up in the dialog, then ✨: the message in the box is the service's, the prompt is the command's, and the key
    /// is in neither the settings nor anything the app shows.
    @MainActor func testTheServiceWritesTheMessageForWhatIsTicked() async throws {
        let service = try MockService()
        defer { service.stop() }
        root = fm.temporaryDirectory.appendingPathComponent("dif-endpoint-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        for arguments in [["init", "-q", "-b", "main"], ["config", "user.name", "Test Author"], ["config", "user.email", "test@example.com"],
                          ["config", "commit.gpgsign", "false"]] { _ = try await Git.run(arguments, in: root) }
        try "one\n".write(to: root.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
        _ = try await Git.run(["add", "-A"], in: root)
        _ = try await Git.run(["commit", "-q", "-m", "Light the first lantern"], in: root)
        try "two\n".write(to: root.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)

        // The shared settings are written to the test runner's defaults: put back as they were.
        let domain = Settings.domain, saved = UserDefaults.standard.persistentDomain(forName: domain)
        let settings = Settings.shared
        let command = settings.aiCommand
        defer {
            (settings.aiCommand, settings.aiEndpoint, settings.aiUsesEndpoint, settings.aiHasKey) = (command, nil, false, false)
            if let saved { UserDefaults.standard.setPersistentDomain(saved, forName: domain) } else { UserDefaults.standard.removePersistentDomain(forName: domain) }
        }
        // Nothing set up, whatever an earlier run that broke off left there.
        (settings.aiCommand, settings.aiEndpoint, settings.aiUsesEndpoint, settings.aiHasKey) = (nil, nil, false, false)
        let store = AppStore(single: SingleRepository(folder: root, roots: [], inRepository: true))
        let keys = MemoryKeys()
        store.aiKeys = keys
        let project = Project(url: root)
        store.addInstalled(project)
        defer { project.stopWatching() }
        store.select(project)
        try await waitUntil { project.hasLoaded && !project.isRefreshing && !project.includedChanges.isEmpty }

        // The first ✨ asks for a command, or the other way, for a service.
        store.generateCommitMessage()
        XCTAssertNotNil(store.dialog?.alternateTitle)
        store.answerDialogAlternate()
        XCTAssertEqual(store.dialog?.moreInputs.first?.isSecret, true)
        let address = "http://127.0.0.1:\(service.port)/v1"
        XCTAssertEqual(service.received.count, 0, "nothing is sent before it is set up")
        store.answerDialog(confirmed: true, text: address, secondText: "small-1", moreTexts: ["sk-test-right"])
        try await waitUntil { project.commitMessage == "Add search ✓\n\n搜索" }
        XCTAssertEqual(service.received.count, 1)
        let request = try XCTUnwrap(service.received.first)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: request.body) as? [String: Any])
        let prompt = (sent["messages"] as? [[String: String]])?.first?["content"] ?? ""
        XCTAssertTrue(prompt.hasPrefix("Write a git commit message") && prompt.contains("- Light the first lantern") && prompt.contains("+two"), prompt)
        XCTAssertEqual(request.headers["authorization"], "Bearer sk-test-right")

        // The key is in the store alone.
        let account = "http://127.0.0.1:\(service.port)"
        XCTAssertEqual(keys.read(account), APIKey("sk-test-right"))
        XCTAssertTrue(settings.aiHasKey)
        XCTAssertFalse("\(UserDefaults.standard.dictionaryRepresentation())".contains("sk-test"))
        // With only a service there is no review; a command chosen before brings it back.
        XCTAssertFalse(store.commands.contains { $0.id == "git.reviewHead" }, "\(settings.aiCommand ?? "-") \(settings.aiUsesEndpoint) \(settings.offersReview)")
        settings.aiCommand = "claude -p"
        XCTAssertTrue(store.commands.contains { $0.id == "git.reviewHead" })
        XCTAssertEqual(store.aiName, "small-1")

        // Another model at the same address keeps the key; another address does not get it.
        store.setAIEndpoint(address: address + "/", model: "small-2", key: nil)
        XCTAssertEqual(settings.aiEndpoint?.model, "small-2")
        XCTAssertTrue(settings.aiHasKey)
        store.setAIEndpoint(address: "https://api.example.com/v1", model: "small-2", key: nil)
        try await waitUntil { settings.aiEndpoint?.host == "api.example.com" }
        XCTAssertFalse(settings.aiHasKey)
        XCTAssertNil(keys.read(account))
        // Cleared: gone, and the command is used again.
        store.setAIEndpoint(address: "", model: "small-2", key: nil)
        XCTAssertNil(settings.aiEndpoint)
        XCTAssertEqual(settings.aiTool, .command("claude -p"))
        XCTAssertEqual(service.received.count, 1, "nothing but the click sends anything")
    }

    @MainActor func testTheChoiceIsKept() {
        let suite = "DifTests.endpoint"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.removePersistentDomain(forName: suite)
        let settings = Settings(defaults: defaults)
        XCTAssertNil(settings.aiTool)
        XCTAssertTrue(settings.offersReview, "nothing chosen: the review asks for a command")
        settings.aiCommand = "claude -p"
        settings.aiEndpoint = endpoint
        settings.save()
        XCTAssertEqual(Settings(defaults: defaults).aiTool, .command("claude -p"), "set up, not in use")
        settings.aiUsesEndpoint = true
        settings.aiHasKey = true
        settings.messageStyle = .custom
        settings.messageRequirements = "开头带任务号\nUse the past tense"
        settings.save()
        let again = Settings(defaults: defaults)
        XCTAssertEqual(again.aiTool, .endpoint(endpoint))
        XCTAssertTrue(again.aiHasKey)
        XCTAssertEqual(again.messageFormat, .custom("开头带任务号\nUse the past tense"))
    }

    @MainActor private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<250 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("timed out", file: file, line: line)
    }
}

/// A stand-in for an AI service on this Mac. /v1 answers as an OpenAI-compatible service does for the key
/// "sk-test-right", /slow after a long while, /moved with a redirect to /v1.
private final class MockService: @unchecked Sendable {
    struct Request {
        var line = ""
        /// Names in lowercase.
        var headers: [String: String] = [:]
        var body = Data()
    }

    private(set) var port: UInt16 = 0
    private let lock = NSLock()
    private var requests: [Request] = []
    private var listener: Int32

    var received: [Request] { lock.withLock { requests } }

    init() throws {
        listener = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let fd = listener
        let bound = withUnsafeMutablePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { p in
            Darwin.bind(fd, p, size) == 0 && getsockname(fd, p, &size) == 0 && Darwin.listen(fd, 8) == 0
        } }
        guard bound else { throw CocoaError(.featureUnsupported) }
        port = UInt16(bigEndian: address.sin_port)
        Thread.detachNewThread { [weak self] in
            while true {
                let c = accept(fd, nil, nil)
                guard c >= 0 else { return }
                var on: Int32 = 1
                setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
                Thread.detachNewThread { self?.serve(c) }
            }
        }
    }

    func stop() {
        lock.withLock {
            if listener >= 0 { close(listener) }
            listener = -1
        }
    }

    private func serve(_ c: Int32) {
        defer { close(c) }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 65536)
        let end = Data("\r\n\r\n".utf8)
        var request = Request()
        while true {
            if let head = data.range(of: end) {
                var lines = String(decoding: data[..<head.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
                request.line = lines.removeFirst()
                for line in lines {
                    guard let colon = line.firstIndex(of: ":") else { continue }
                    request.headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
                }
                let length = Int(request.headers["content-length"] ?? "") ?? 0
                if data.count - head.upperBound >= length {
                    request.body = Data(data[head.upperBound..<(head.upperBound + length)])
                    break
                }
            }
            let n = read(c, &buffer, buffer.count)
            guard n > 0 else { return }
            data.append(contentsOf: buffer[..<n])
        }
        lock.withLock { requests.append(request) }
        let path = request.line.split(separator: " ").dropFirst().first ?? ""
        var status = "200 OK", extra = "", body = "{}"
        if path.hasPrefix("/slow") {
            sleep(5)
        } else if path.hasPrefix("/moved") {
            (status, extra, body) = ("307 Temporary Redirect", "Location: /v1/chat/completions\r\n", "")
        } else if let key = request.headers["authorization"], key != "Bearer sk-test-right" {
            (status, body) = ("401 Unauthorized", #"{"error":{"message":"Incorrect API key provided: sk-te*rong","code":"invalid_api_key"}}"#)
        } else if (try? JSONSerialization.jsonObject(with: request.body) as? [String: Any])?["model"] as? String != "small-1" {
            (status, body) = ("404 Not Found", #"{"error":{"message":"model not found, try pulling it first","code":null}}"#)
        } else {
            body = #"{"choices":[{"message":{"role":"assistant","content":"Add search \u2713\n\n搜索"},"finish_reason":"stop"}]}"#
        }
        let reply = Array("HTTP/1.1 \(status)\r\nContent-Type: application/json\r\nContent-Length: \(body.utf8.count)\r\n\(extra)Connection: close\r\n\r\n\(body)".utf8)
        _ = reply.withUnsafeBytes { write(c, $0.baseAddress, $0.count) }
    }
}
