import Foundation

/// The network proxy (Settings → Network proxy, #66) for SSH remotes: git runs an ssh whose ProxyCommand is this
/// app itself, `DiffCode --proxy-relay %h %p`, with the proxy in DIFFCODE_PROXY_RELAY. It connects to the remote
/// through the proxy (HTTP CONNECT, SOCKS5 or SOCKS4a) and passes bytes between it and ssh. The Mac's own nc would
/// do for SOCKS, but takes only HTTP/1.0 replies to CONNECT, and the proxies people run answer HTTP/1.1.
public enum ProxyRelay {
    static let environmentKey = "DIFFCODE_PROXY_RELAY"

    enum Kind: Equatable { case http, socks5, socks4 }

    struct Address: Equatable {
        var kind: Kind
        var host: String
        var port: UInt16
        var user: String?
        var password: String?
    }

    struct Failure: Error, CustomStringConvertible {
        let description: String
    }

    /// `--proxy-relay <host> <port>`: relays, and returns the exit status; nil for any other arguments.
    public static func main(_ arguments: [String]) -> Int32? {
        guard arguments.count > 1, arguments[1] == "--proxy-relay" else { return nil }
        guard arguments.count > 3, let port = UInt16(arguments[3]) else {
            FileHandle.standardError.write(Data("usage: DiffCode --proxy-relay <host> <port>\n".utf8))
            return 2
        }
        let host = arguments[2]
        guard let proxy = ProcessInfo.processInfo.environment[environmentKey]?.trimmingCharacters(in: .whitespaces),
              !proxy.isEmpty else {
            FileHandle.standardError.write(Data("DiffCode: no proxy in \(environmentKey)\n".utf8))
            return 2
        }
        signal(SIGPIPE, SIG_IGN)
        do {
            let socket = try open(proxy: proxy, host: host, port: port)
            pump(socket)
            return 0
        } catch {
            FileHandle.standardError.write(Data("DiffCode: could not reach \(host):\(port) through the proxy \(withoutPassword(proxy)): \(error)\n".utf8))
            return 1
        }
    }

    // MARK: The proxy's address

    /// A proxy address as git takes it, `[scheme://][user[:password]@]host[:port]`, with git's default port,
    /// 1080, when it names none; nil for a scheme no relay speaks.
    static func parse(_ proxy: String) -> Address? {
        let schemeEnd = proxy.range(of: "://")
        let scheme = schemeEnd.map { proxy[..<$0.lowerBound].lowercased() } ?? "http"
        let rest = schemeEnd.map { String(proxy[$0.upperBound...]) } ?? proxy
        let kind: Kind
        switch scheme {
        case "http", "https": kind = .http
        case "socks", "socks5", "socks5h": kind = .socks5
        case "socks4", "socks4a": kind = .socks4
        default: return nil
        }
        let authority = rest.split(separator: "/", omittingEmptySubsequences: false).first.map(String.init) ?? ""
        var hostPart = authority
        var user: String?, password: String?
        if let at = authority.range(of: "@", options: .backwards) {
            hostPart = String(authority[at.upperBound...])
            let login = authority[..<at.lowerBound]
            let pieces = login.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            user = pieces[0].removingPercentEncoding ?? pieces[0]
            password = pieces.count > 1 ? (pieces[1].removingPercentEncoding ?? pieces[1]) : ""
        }
        guard !hostPart.isEmpty, !hostPart.contains(where: \.isWhitespace) else { return nil }
        var host = hostPart
        var port: UInt16 = 1080
        if let colon = hostPart.range(of: ":", options: .backwards), !hostPart[..<colon.lowerBound].hasSuffix(":"),
           let number = UInt16(hostPart[colon.upperBound...]) {
            host = String(hostPart[..<colon.lowerBound])
            port = number
        }
        if host.hasPrefix("["), host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
        guard !host.isEmpty else { return nil }
        return Address(kind: kind, host: host, port: port, user: user, password: password)
    }

    /// The proxy for messages, any password left out.
    static func withoutPassword(_ proxy: String) -> String {
        guard let at = proxy.range(of: "@", options: .backwards) else { return proxy }
        let scheme = proxy.range(of: "://").map { String(proxy[..<$0.upperBound]) } ?? ""
        return scheme + proxy[at.upperBound...]
    }

    /// The ssh git runs for SSH remotes, with this program as its ProxyCommand. Git runs it through a shell, and
    /// ssh the ProxyCommand through another: the path is single-quoted for ssh's shell, `%` doubled for ssh's own
    /// expansion, and `\`, `"`, `$` and `` ` `` escaped for the double quotes around it all in git's shell.
    static func sshCommand(relay executable: String) -> String {
        let quoted = "'" + executable.replacingOccurrences(of: "%", with: "%%").replacingOccurrences(of: "'", with: "'\\''") + "'"
        var forShell = ""
        for c in "\(quoted) --proxy-relay %h %p" {
            if "\\\"$`".contains(c) { forShell.append("\\") }
            forShell.append(c)
        }
        return "ssh -o \"ProxyCommand=\(forShell)\""
    }

    // MARK: Relaying

    /// A connected socket to host:port through the proxy, its handshake done.
    static func open(proxy: String, host: String, port: UInt16) throws -> Int32 {
        guard let address = parse(proxy) else { throw Failure(description: "not a proxy address (http://, socks5://, socks4://)") }
        let fd = try connect(address.host, address.port)
        do {
            try handshake(fd, address, host: host, port: port)
            return fd
        } catch {
            close(fd)
            throw error
        }
    }

    private static func connect(_ host: String, _ port: UInt16) throws -> Int32 {
        var hints = addrinfo()
        hints.ai_family = AF_UNSPEC
        hints.ai_socktype = SOCK_STREAM
        var list: UnsafeMutablePointer<addrinfo>?
        let status = getaddrinfo(host, String(port), &hints, &list)
        guard status == 0, let first = list else { throw Failure(description: String(cString: gai_strerror(status))) }
        defer { freeaddrinfo(list) }
        var lastError = ECONNREFUSED
        var entry: UnsafeMutablePointer<addrinfo>? = first
        while let a = entry {
            let fd = socket(a.pointee.ai_family, a.pointee.ai_socktype, a.pointee.ai_protocol)
            if fd >= 0 {
                var on: Int32 = 1
                setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
                if Darwin.connect(fd, a.pointee.ai_addr, a.pointee.ai_addrlen) == 0 { return fd }
                lastError = errno
                close(fd)
            }
            entry = a.pointee.ai_next
        }
        throw Failure(description: String(cString: strerror(lastError)))
    }

    private static func handshake(_ fd: Int32, _ proxy: Address, host: String, port: UInt16) throws {
        var wait = timeval(tv_sec: 30, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &wait, socklen_t(MemoryLayout<timeval>.size))
        defer {
            var forever = timeval(tv_sec: 0, tv_usec: 0)
            setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &forever, socklen_t(MemoryLayout<timeval>.size))
        }
        let portBytes = [UInt8(port >> 8), UInt8(port & 0xFF)]
        switch proxy.kind {
        case .http:
            var request = "CONNECT \(host):\(port) HTTP/1.1\r\nHost: \(host):\(port)\r\n"
            if let user = proxy.user {
                request += "Proxy-Authorization: Basic \(Data("\(user):\(proxy.password ?? "")".utf8).base64EncodedString())\r\n"
            }
            request += "\r\n"
            try write(fd, Array(request.utf8))
            // The reply's head, a byte at a time: what follows it is the remote's.
            var head: [UInt8] = []
            while !(head.suffix(4) == [13, 10, 13, 10] || head.suffix(2) == [10, 10]) {
                guard head.count < 16 * 1024, let byte = try read(fd, 1).first else {
                    throw Failure(description: "the proxy closed the connection")
                }
                head.append(byte)
            }
            let status = String(decoding: head, as: UTF8.self).components(separatedBy: "\n").first?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let code = status.split(separator: " ").dropFirst().first.map(String.init) ?? ""
            guard status.hasPrefix("HTTP/1."), code.hasPrefix("2") else { throw Failure(description: "the proxy answered \(status)") }
        case .socks5:
            let login = proxy.user.map { ($0, proxy.password ?? "") }
            try write(fd, login == nil ? [5, 1, 0] : [5, 2, 0, 2])
            let chosen = try readExactly(fd, 2)
            if chosen == [5, 2], let (user, password) = login {
                let name = Array(user.utf8.prefix(255)), secret = Array(password.utf8.prefix(255))
                try write(fd, [1, UInt8(name.count)] + name + [UInt8(secret.count)] + secret)
                guard try readExactly(fd, 2)[1] == 0 else { throw Failure(description: "the proxy did not take the user name and password") }
            } else if chosen != [5, 0] {
                throw Failure(description: "the proxy asks for a login DiffCode cannot give")
            }
            // The name, not an address: the proxy looks it up, as socks5h:// asks.
            let name = Array(host.utf8.prefix(255))
            try write(fd, [5, 1, 0, 3, UInt8(name.count)] + name + portBytes)
            let head = try readExactly(fd, 4)
            guard head[1] == 0 else { throw Failure(description: "the proxy could not connect (SOCKS5 reply \(head[1]))") }
            switch head[3] {
            case 1: _ = try readExactly(fd, 4 + 2)
            case 4: _ = try readExactly(fd, 16 + 2)
            case 3: _ = try readExactly(fd, Int(try readExactly(fd, 1)[0]) + 2)
            default: throw Failure(description: "the proxy's reply made no sense")
            }
        case .socks4:
            // SOCKS4a: the name goes to the proxy, after an address that says so.
            var request: [UInt8] = [4, 1]
            request += portBytes
            request += [0, 0, 0, 1]
            request += Array((proxy.user ?? "").utf8) + [0]
            request += Array(host.utf8) + [0]
            try write(fd, request)
            let reply = try readExactly(fd, 8)
            guard reply[1] == 0x5A else { throw Failure(description: "the proxy could not connect (SOCKS4 reply \(reply[1]))") }
        }
    }

    /// Bytes both ways between the socket and stdin/stdout, until the remote or ssh ends.
    static func pump(_ fd: Int32, input: Int32 = STDIN_FILENO, output: Int32 = STDOUT_FILENO) {
        Thread.detachNewThread {
            var buffer = [UInt8](repeating: 0, count: 32 * 1024)
            while true {
                let n = Darwin.read(input, &buffer, buffer.count)
                if n <= 0 { break }
                if (try? write(fd, Array(buffer[..<n]))) == nil { break }
            }
            shutdown(fd, SHUT_WR)
        }
        var buffer = [UInt8](repeating: 0, count: 32 * 1024)
        while true {
            let n = Darwin.read(fd, &buffer, buffer.count)
            if n <= 0 { return }
            if (try? write(output, Array(buffer[..<n]))) == nil { return }
        }
    }

    private static func write(_ fd: Int32, _ bytes: [UInt8]) throws {
        var done = 0
        while done < bytes.count {
            let n = bytes[done...].withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
            if n < 0 {
                if errno == EINTR { continue }
                throw Failure(description: String(cString: strerror(errno)))
            }
            done += n
        }
    }

    private static func read(_ fd: Int32, _ count: Int) throws -> [UInt8] {
        var buffer = [UInt8](repeating: 0, count: count)
        while true {
            let n = Darwin.read(fd, &buffer, count)
            if n < 0, errno == EINTR { continue }
            if n < 0 { throw Failure(description: errno == EAGAIN ? "the proxy did not answer" : String(cString: strerror(errno))) }
            return Array(buffer[..<n])
        }
    }

    private static func readExactly(_ fd: Int32, _ count: Int) throws -> [UInt8] {
        var bytes: [UInt8] = []
        while bytes.count < count {
            let more = try read(fd, count - bytes.count)
            if more.isEmpty { throw Failure(description: "the proxy closed the connection") }
            bytes += more
        }
        return bytes
    }
}
