import Foundation

/// A remote's address written the other way (#205): an https one for SSH and an SSH one for https, on the hosts that take
/// both with the same path. An address this cannot be said of (a folder, a server of one's own reached by its path, a port
/// of its own) has no other.
enum RemoteAddress {
    struct Other: Equatable {
        var url: String
        var isSSH: Bool
    }

    private struct Parts {
        var host: String
        var path: String
        var isSSH: Bool
        /// The user git logs in as; nil when the address names none.
        var user: String?
    }

    /// The other names of hosts that also take SSH where a firewall lets only https through.
    private static let sideDoors = ["ssh.github.com": "github.com", "altssh.gitlab.com": "gitlab.com", "altssh.bitbucket.org": "bitbucket.org"]
    private static let publicHosts: Set<String> = ["github.com", "gitlab.com", "bitbucket.org", "gitee.com", "codeberg.org", azureSSH]
    private static let azure = "dev.azure.com", azureSSH = "ssh.dev.azure.com"

    /// - Parameter resolving: what the SSH configuration calls a host by its real name (`Host github-work`), asked only
    ///   where an SSH address becomes an https one.
    static func other(_ url: String, resolving: (String) -> String = { $0 }) -> Other? {
        guard let parts = parse(url) else { return nil }
        if parts.isSSH {
            let host = webHost(parts.host, resolving: resolving)
            guard parts.user == "git" || publicHosts.contains(host) else { return nil }
            guard host == azureSSH else { return Other(url: "https://\(host)/\(parts.path)", isSSH: false) }
            let names = parts.path.split(separator: "/")
            guard names.count == 4, names[0] == "v3" else { return nil }
            return Other(url: "https://\(azure)/\(names[1])/\(names[2])/_git/\(names[3])", isSSH: false)
        }
        if parts.host == azure {
            let names = parts.path.split(separator: "/")
            // A project's first repository goes by the project's name, which its address leaves out.
            if names.count == 3, names[1] == "_git" { return Other(url: "git@\(azureSSH):v3/\(names[0])/\(names[2])/\(names[2])", isSSH: true) }
            guard names.count == 4, names[2] == "_git" else { return nil }
            return Other(url: "git@\(azureSSH):v3/\(names[0])/\(names[1])/\(names[3])", isSSH: true)
        }
        return Other(url: "git@\(parts.host):\(parts.path)", isSSH: true)
    }

    /// The host an SSH address names, to be looked up in the SSH configuration; nil for any other address.
    static func sshHost(_ url: String) -> String? {
        parse(url).flatMap { $0.isSSH ? $0.host : nil }
    }

    private static func webHost(_ host: String, resolving: (String) -> String) -> String {
        let named = sideDoors[host] ?? host
        if publicHosts.contains(named) { return named }
        let found = resolving(host).lowercased()
        let real = sideDoors[found] ?? found
        // `Host github.com-work` is a name for this computer only. One that reads as a real name is kept: what is
        // configured for it may be an address no certificate is made out to.
        let isAlias = !host.contains(".") || host.split(separator: ".").last.map { $0.contains("-") && !$0.hasPrefix("xn--") } ?? true
        return isHost(real) && (publicHosts.contains(real) || isAlias) ? real : host
    }

    private static func parse(_ url: String) -> Parts? {
        let text = url.trimmingCharacters(in: .whitespacesAndNewlines)
        var parts: Parts
        var authority: Substring
        if let scheme = text.range(of: "://") {
            let name = text[..<scheme.lowerBound].lowercased(), rest = text[scheme.upperBound...]
            guard ["http", "https", "ssh", "git+ssh"].contains(name), let slash = rest.firstIndex(of: "/") else { return nil }
            authority = rest[..<slash]
            parts = Parts(host: "", path: String(rest[rest.index(after: slash)...]), isSSH: name.hasSuffix("ssh"))
        } else {
            // As scp writes it: [user@]host:path, the path from where the server puts git. One from its root is a server's own.
            guard let colon = text.firstIndex(of: ":"), !text[..<colon].contains("/") else { return nil }
            authority = text[..<colon]
            parts = Parts(host: "", path: String(text[text.index(after: colon)...]), isSSH: true)
            if parts.path.hasPrefix("/") { return nil }
        }
        if let at = authority.lastIndex(of: "@") {
            parts.user = String(authority[..<at])
            authority = authority[authority.index(after: at)...]
        }
        var port: Substring?
        if let colon = authority.lastIndex(of: ":") {
            port = authority[authority.index(after: colon)...]
            authority = authority[..<colon]
        }
        parts.host = authority.lowercased()
        // Another port says nothing of the one the other way in is at.
        let usual = port.map { parts.isSSH ? $0 == "22" || $0 == "443" && sideDoors[parts.host] != nil : $0 == "443" || $0 == "80" } ?? true
        while parts.path.hasSuffix("/") { parts.path.removeLast() }
        let names = parts.path.split(separator: "/", omittingEmptySubsequences: false)
        guard usual, isHost(parts.host), names.count > 1, !names.contains(where: { $0.isEmpty || $0 == ".." || $0.hasPrefix("~") }),
              !parts.path.contains(where: { $0.isWhitespace || "?#\\".contains($0) }) else { return nil }
        // Hosts with other paths for SSH, or none: Bitbucket's own server, Azure's old name, AWS, Google.
        guard names[0] != "scm", !parts.host.hasSuffix("visualstudio.com"), !parts.host.hasPrefix("git-codecommit."),
              parts.host != "source.developers.google.com" else { return nil }
        return parts
    }

    /// A name (longer than a drive's letter), and nothing a command could take for an option.
    private static func isHost(_ text: String) -> Bool {
        text.utf8.count > 1 && text.first != "-" && text.first != "."
            && text.utf8.allSatisfy { $0 >= 0x61 && $0 <= 0x7A || $0 >= 0x30 && $0 <= 0x39 || $0 == 0x2D || $0 == 0x2E || $0 == 0x5F }
    }
}

extension Git {
    /// The real name of a host the SSH configuration may have another one for: asked of the `ssh` git itself uses, where
    /// the repository is. The name given when there is none, or no telling.
    static func sshHostName(_ host: String, in dir: URL) async -> String {
        let out = (try? await runString(["-c", "alias.diffcode-ssh-host=!ssh -G \(host)", "diffcode-ssh-host"], in: dir)) ?? ""
        return sshHostName(inConfiguration: out) ?? host
    }

    /// The `hostname` line of what `ssh -G` prints.
    static func sshHostName(inConfiguration text: String) -> String? {
        text.split(whereSeparator: \.isNewline).first { $0.hasPrefix("hostname ") }
            .map { $0.dropFirst("hostname ".count).trimmingCharacters(in: .whitespaces) }.flatMap { $0.isEmpty ? nil : $0 }
    }
}
