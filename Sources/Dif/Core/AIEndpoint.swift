import Foundation

/// A service with an OpenAI-compatible API writing commit messages (#123): DeepSeek, Kimi, Qwen, OpenRouter, Ollama on
/// this Mac… The user gives its address, a model and a key; a click on ✨ sends it the prompt the AI command would get,
/// and nothing else is ever sent. The key is in the Keychain (see `AIKeyStore`), never in the settings.
struct AIEndpoint: Equatable, Sendable {
    /// The service's base address, as its documentation gives it.
    var address: String
    var model: String

    /// The service's host, for the interface: "api.deepseek.com".
    var host: String { (try? Address(address))?.host ?? address }

    /// Which service a saved key belongs to: a key is only ever sent to the address it was typed for.
    var account: String? { (try? Address(address))?.origin }

    /// How long an answer may take: a model that thinks first, or one on this Mac, can need minutes.
    static let answerTimeout: TimeInterval = 300

    // MARK: The address

    /// An address taken apart.
    struct Address: Equatable, Sendable {
        var isSecure: Bool
        /// Without the brackets of an IPv6 address.
        var host: String
        var port: Int?
        /// Ends in `/chat/completions`.
        var path: String

        /// The address a request goes to, from the base address a provider documents (`https://api.deepseek.com`,
        /// `https://api.moonshot.cn/v1`, `http://localhost:11434/v1/`) or the whole one, ending in `/chat/completions`.
        /// Without a scheme it is https, or http on the local network; http anywhere else is refused, for the key and
        /// the code would travel in the open.
        init(_ text: String) throws {
            let invalid = AICommand.Failure(message: L("This is not a web address", "这不是一个网址"))
            let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
            var scheme: String?
            var rest = Substring(text)
            if let mark = text.range(of: "://") {
                scheme = text[..<mark.lowerBound].lowercased()
                rest = text[mark.upperBound...]
            }
            guard text.unicodeScalars.allSatisfy({ (0x21...0x7E).contains($0.value) && !"\"'<>\\`{}|^".unicodeScalars.contains($0) }) else { throw invalid }
            guard !rest.contains(where: { "?#@".contains($0) }) else {
                // The settings keep the address as it is, so a key must not hide in it.
                throw AICommand.Failure(message: L("Leave out the part from ?, # or @: the key has a field of its own",
                                                   "去掉 ?、#、@ 这类部分，密钥填在下面单独的一栏里"))
            }
            let slash = rest.firstIndex(of: "/") ?? rest.endIndex
            let authority = rest[..<slash]
            var base = String(rest[slash...])
            var portText: Substring?
            if authority.hasPrefix("[") {
                guard let end = authority.firstIndex(of: "]") else { throw invalid }
                host = authority[authority.index(after: authority.startIndex)..<end].lowercased()
                guard Self.ipv6(host) != nil else { throw invalid }
                let after = authority[authority.index(after: end)...]
                if !after.isEmpty {
                    guard after.hasPrefix(":") else { throw invalid }
                    portText = after.dropFirst()
                }
            } else {
                let parts = authority.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
                host = (parts.first ?? "").lowercased()
                portText = parts.count > 1 ? parts[1] : nil
                let labels = host.split(separator: ".", omittingEmptySubsequences: false)
                guard !labels.isEmpty, labels.allSatisfy({ label in
                    !label.isEmpty && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }
                }) else { throw invalid }
            }
            port = nil
            if let portText {
                guard portText.allSatisfy({ $0.isASCII && $0.isNumber }), let number = Int(portText), (1...65535).contains(number) else { throw invalid }
                port = number
            }
            let local = Self.isLocal(host)
            switch scheme {
            case "https": isSecure = true
            case "http" where local: isSecure = false
            case "http":
                throw AICommand.Failure(message: L("Use https://: http is only for this computer and the local network",
                                                   "请用 https://：http 只能用于本机和局域网"))
            case nil: isSecure = !local
            default: throw invalid
            }
            while base.hasSuffix("/") { base.removeLast() }
            path = base.hasSuffix("/chat/completions") ? base : base + "/chat/completions"
        }

        /// `https://api.deepseek.com`, with the port when it is not the usual one.
        var origin: String {
            let name = host.contains(":") ? "[\(host)]" : host
            let usual = isSecure ? 443 : 80
            return (isSecure ? "https://" : "http://") + name + (port.map { $0 == usual ? "" : ":\($0)" } ?? "")
        }

        var text: String { origin + path }

        /// A service on this Mac, reached without any proxy.
        var isLoopback: Bool {
            host == "localhost" || Self.ipv4(host)?[0] == 127 || Self.ipv6(host) == Array(repeating: 0, count: 15) + [1]
        }

        /// Whether `host` is this computer or one on the local network, where a connection may go unencrypted. These
        /// are also the ones `NSAllowsLocalNetworking` in Info.plist lets http through to.
        static func isLocal(_ host: String) -> Bool {
            if let ip = ipv4(host) {
                return ip[0] == 127 || ip[0] == 10 || (ip[0] == 172 && (16...31).contains(ip[1])) || (ip[0] == 192 && ip[1] == 168)
                    || (ip[0] == 169 && ip[1] == 254)
            }
            if let ip = ipv6(host) {
                // ::1, fc00::/7 and fe80::/10.
                return ip == Array(repeating: 0, count: 15) + [1] || ip[0] & 0xFE == 0xFC || (ip[0] == 0xFE && ip[1] & 0xC0 == 0x80)
            }
            return host.hasSuffix(".local") || (!host.contains(".") && host.contains(where: \.isLetter))
        }

        private static func ipv4(_ text: String) -> [UInt8]? {
            var address = in_addr()
            guard inet_pton(AF_INET, text, &address) == 1 else { return nil }
            return withUnsafeBytes(of: &address) { Array($0) }
        }

        private static func ipv6(_ text: String) -> [UInt8]? {
            var address = in6_addr()
            guard inet_pton(AF_INET6, text, &address) == 1 else { return nil }
            return withUnsafeBytes(of: &address) { Array($0) }
        }
    }

    // MARK: Asking

    /// The request's body: the prompt as the one message, answered in one piece. Nothing else is asked for, since some
    /// services refuse what they do not know.
    static func body(model: String, prompt: String) throws -> Data {
        struct Body: Encodable {
            struct Message: Encodable {
                var role = "user"
                var content: String
            }
            var model: String
            var messages: [Message]
            var stream = false
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        return try encoder.encode(Body(model: model, messages: [.init(content: prompt)]))
    }

    /// Asks the service to answer `prompt`, and returns its text. It goes through the system's proxy (straight there
    /// for this Mac); a redirect, which could take the key elsewhere, is not followed. Cancelling the task stops it.
    func ask(_ prompt: String, key: APIKey?, timeout: TimeInterval = answerTimeout) async throws -> String {
        let address = try Address(address)
        guard let url = URL(string: address.text) else { throw AICommand.Failure(message: L("This is not a web address", "这不是一个网址")) }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        request.httpMethod = "POST"
        request.httpBody = try Self.body(model: model, prompt: prompt)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        request.setValue("DiffCode/\(version ?? "0")", forHTTPHeaderField: "User-Agent")
        if let key { request.setValue("Bearer " + key.text, forHTTPHeaderField: "Authorization") }
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = timeout
        configuration.timeoutIntervalForResource = timeout
        configuration.urlCache = nil
        configuration.urlCredentialStorage = nil
        configuration.httpCookieStorage = nil
        if address.isLoopback { configuration.connectionProxyDictionary = [:] }
        let session = URLSession(configuration: configuration, delegate: StaysPut(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let data: Data, response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            if Task.isCancelled || (error as? URLError)?.code == .cancelled { throw CancellationError() }
            throw Self.notReached(address, error: error, key: key)
        }
        try Task.checkCancellation()
        return try read(status: (response as? HTTPURLResponse)?.statusCode ?? 0, body: data, key: key)
    }

    /// Hands a redirect back as the answer.
    private final class StaysPut: NSObject, URLSessionTaskDelegate {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest) async -> URLRequest? { nil }
    }

    /// `text` without the key, should a service repeat it.
    private static func without(_ key: APIKey?, _ text: String) -> String {
        key.map { text.replacingOccurrences(of: $0.text, with: "•••") } ?? text
    }

    /// Why no answer came.
    static func notReached(_ address: Address, error: Error, key: APIKey? = nil) -> AICommand.Failure {
        let host = address.host
        switch (error as? URLError)?.code {
        case .cannotFindHost?, .dnsLookupFailed?:
            return .init(message: L("“\(host)” could not be found. Check the address and the network.", "找不到“\(host)”。请检查地址和网络。"))
        case .cannotConnectToHost?, .networkConnectionLost?, .notConnectedToInternet?:
            if address.isLoopback {
                return .init(message: L("Nothing answers at “\(host)”. Is the service running?", "“\(host)”上没有服务在响应。它启动了吗？"))
            }
            let message = L("Could not connect to “\(host)”. Check the address and the network.", "连接不上“\(host)”。请检查地址和网络。")
            // macOS asks once before an app reaches other computers on the network, and refuses quietly from then on.
            return .init(message: !Address.isLocal(host) ? message : message
                + L(" DiffCode also has to be allowed in System Settings › Privacy & Security › Local Network.",
                    "另外，“系统设置 › 隐私与安全性 › 本地网络”里要允许 DiffCode。"))
        case .timedOut?:
            return .init(message: L("“\(host)” took too long to answer.", "“\(host)”太久没有回答。"))
        case .secureConnectionFailed?, .serverCertificateUntrusted?, .serverCertificateHasBadDate?, .serverCertificateNotYetValid?,
             .serverCertificateHasUnknownRoot?, .clientCertificateRejected?, .clientCertificateRequired?, .appTransportSecurityRequiresSecureConnection?:
            return .init(message: L("The secure connection to “\(host)” failed.", "与“\(host)”的安全连接失败。"))
        default:
            return .init(message: L("The request to “\(host)” failed.", "向“\(host)”发送请求失败。"), output: without(key, error.localizedDescription))
        }
    }

    // MARK: The answer

    /// The text of an answer with `status`; or throws what went wrong, with the service's own words.
    func read(status: Int, body: Data, key: APIKey?) throws -> String {
        let host = host
        let json = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
        let said = Self.serviceError(json)
        if (200..<300).contains(status) {
            let choice = (json?["choices"] as? [[String: Any]])?.first
            if let content = (choice?["message"] as? [String: Any])?["content"] {
                let answer = Self.withoutThinking(Self.text(of: content)).trimmingCharacters(in: .whitespacesAndNewlines)
                if !answer.isEmpty { return answer }
                throw AICommand.Failure(message: choice?["finish_reason"] as? String == "length"
                    ? L("“\(model)” reached its length limit before it answered. Send less, or use another model.",
                        "“\(model)”还没答完就到了长度上限。可以少发一些改动，或换一个模型。")
                    : L("“\(model)” answered with nothing.", "“\(model)”的回答是空的。"))
            }
            if said.words.isEmpty {
                throw AICommand.Failure(message: L("“\(host)” did not answer as an OpenAI-compatible API does. Check the address: many end in /v1.",
                                                   "“\(host)”的回答不符合 OpenAI 兼容接口的格式。请检查地址，很多服务的地址以 /v1 结尾。"))
            }
        }
        var output = Self.without(key, said.words)
        let message: String
        switch status {
        case 401:
            // Not the service's words here: some repeat part of the key in them.
            output = ""
            message = key != nil ? L("“\(host)” did not accept the key. Check it in the API settings.", "“\(host)”不接受这个密钥。请在接口设置里检查密钥。")
                                 : L("“\(host)” needs a key, and none is set.", "“\(host)”需要密钥，还没有填写。")
        case _ where Self.namesUnknownModel(said.words, code: said.code):
            message = L("“\(host)” has no model “\(model)”.", "“\(host)”没有“\(model)”这个模型。")
        case 402: message = L("The account at “\(host)” has run out of credit.", "“\(host)”的账户余额不足。")
        case 403: message = L("“\(host)” refused the request.", "“\(host)”拒绝了这次请求。")
        case 404, 405:
            message = L("There is no chat API at this address of “\(host)”. Check the address: many end in /v1.",
                        "“\(host)”的这个地址上没有对话接口。请检查地址，很多服务的地址以 /v1 结尾。")
        case 408, 504: message = L("“\(host)” took too long to answer.", "“\(host)”太久没有回答。")
        case 413: message = L("The changes are too large for “\(host)”.", "改动太大，“\(host)”不接受。")
        case 429: message = L("“\(host)” is limiting requests, or the quota is used up.", "“\(host)”限制了请求频率，或额度已用完。")
        case 300..<400:
            message = L("“\(host)” sends requests on to another address. Enter that one instead.", "“\(host)”把请求转到了另一个地址。请直接填那个地址。")
        case 500..<600: message = L("“\(host)” has a problem of its own (HTTP \(status)).", "“\(host)”自己出了问题（HTTP \(status)）。")
        case 200..<300: message = L("“\(host)” answered with an error.", "“\(host)”返回了错误。")
        default: message = L("“\(host)” refused the request (HTTP \(status)).", "“\(host)”拒绝了这次请求（HTTP \(status)）。")
        }
        throw AICommand.Failure(message: message, output: output)
    }

    /// A message's content: a string, or on some services a list of parts with text.
    private static func text(of content: Any) -> String {
        if let text = content as? String { return text }
        return (content as? [[String: Any]])?.compactMap { $0["text"] as? String }.joined() ?? ""
    }

    /// The answer after what some models on Ollama and the like put before it, between `<think>` and `</think>`.
    private static func withoutThinking(_ text: String) -> String {
        guard text.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("<think>") else { return text }
        return text.range(of: "</think>").map { String(text[$0.upperBound...]) } ?? ""
    }

    /// What a service says went wrong, and its code for it: `{"error": {"message": …, "code": …}}`, or one of the
    /// plainer shapes some use.
    private static func serviceError(_ json: [String: Any]?) -> (words: String, code: String) {
        func plain(_ value: Any?) -> String {
            ((value as? String) ?? (value as? NSNumber)?.stringValue ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let error = json?["error"] as? [String: Any]
        let words = [plain(error?["message"]), plain(json?["error"]), plain(json?["message"]), plain(json?["detail"])].first { !$0.isEmpty } ?? ""
        return (String(words.prefix(2000)), [plain(error?["code"]), plain(error?["type"]), plain(json?["code"])].joined(separator: " "))
    }

    /// Whether the error is about the model's name, for which services use 400 and 404 alike.
    private static func namesUnknownModel(_ words: String, code: String) -> Bool {
        let words = words.lowercased(), code = code.lowercased()
        let unknown = ["not found", "not exist", "not a valid model", "invalid model", "unknown model", "no such model", "not supported",
                       "supported api model names"]
        return code.contains("model_not_found") || code.contains("model_not_exist")
            || (words.contains("model") && unknown.contains(where: words.contains)) || words.contains("模型不存在")
    }
}

/// What writes commit messages (#35, #123): a command line of the user's own, or a service with an OpenAI-compatible API.
enum AITool: Equatable, Sendable {
    case command(String)
    case endpoint(AIEndpoint)

    /// For the menus and the tooltips: the command's program, or the service's model.
    var name: String {
        switch self {
        case .command(let command): AICommand.name(of: command)
        case .endpoint(let endpoint): endpoint.model
        }
    }
}
