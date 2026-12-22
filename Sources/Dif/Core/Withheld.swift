import Foundation

/// What of a diff an AI is not shown (#149): the lines of files that hold keys, those of lock files, and in every other
/// file the tokens, keys and passwords themselves. What reads the diff is told so by the notes left in their place.
/// `withheld.rs` goes by the same rules for Windows and Linux, and both are tested on the same lines.
enum Withheld {
    /// Stands for a secret inside a line.
    static let leftOut = "[left out]"

    enum FileKind {
        /// Holds keys or passwords by its name: `.env`, `id_rsa`, `credentials.json`…
        case secret
        /// Written by a package manager: long, and nothing to read in it.
        case lock
        /// Values stand without quotes: YAML, properties, shell scripts, dotfiles.
        case settings
        /// Prose, where only `NAME=value` is one.
        case text
        case code
    }

    /// `diff` (or `git show`'s output) without what an AI has no need to see.
    static func fromDiff(_ diff: String) -> String {
        let all = Array(diff.utf8)
        var out: [UInt8] = []
        out.reserveCapacity(all.count)
        var kind = FileKind.text
        // In a hunk; before the first one of a file its lines are git's own.
        var inHunk = false
        var key = KeyBlock()
        // The lines of a file left out whole: how many were added and removed, once there are any.
        var whole: (added: Int, removed: Int)?
        func close() {
            guard let counted = whole else { return }
            whole = nil
            let why = kind == .lock ? "a lock file" : "the file may hold secrets"
            out += Array("[+\(counted.added) -\(counted.removed) lines left out: \(why)]\n".utf8)
        }
        var at = 0
        while at < all.count {
            let end = all[at...].firstIndex(of: newline).map { $0 + 1 } ?? all.count
            let line = all[at..<end]
            at = end
            let first = line.first!
            let isFile = line.starts(with: fileStart)
            if isFile || (inHunk && !hunkMarks.contains(first)) {
                close()
                key = KeyBlock()
                inHunk = false
                kind = isFile ? kindOfHeader(String(decoding: line, as: UTF8.self)) : .text
                if isFile {
                    out += line
                    continue
                }
            } else if first == UInt8(ascii: "@") {
                inHunk = true
                key = KeyBlock()
            }
            if inHunk, kind == .secret || kind == .lock {
                var counted = whole ?? (0, 0)
                if first == UInt8(ascii: "+") { counted.added += 1 }
                if first == UInt8(ascii: "-") { counted.removed += 1 }
                whole = counted
                continue
            }
            if !inHunk, headers.contains(where: { line.starts(with: $0) }) {
                out += line
            } else {
                push(line, to: &out, hasMark: inHunk && first != UInt8(ascii: "@"), kind: kind, key: &key)
            }
        }
        close()
        return String(decoding: out, as: UTF8.self)
    }

    /// Whether anything was left out of a text made by `fromDiff`.
    static func isMarked(_ text: String) -> Bool {
        text.contains(leftOut) || text.contains(" left out: ")
    }

    private static let newline = UInt8(ascii: "\n")
    private static let fileStart = Array("diff --".utf8)
    private static let hunkMarks = Set(" +-\\@".utf8)
    private static let headers = ["index ", "--- ", "+++ ", "similarity ", "rename ", "copy ", "new file ", "deleted file ",
                                  "old mode ", "new mode "].map { Array($0.utf8) }

    // MARK: - Files

    /// The kind of the file a `diff --git a/… b/…` (or `diff --cc …`) line is about; its old name counts as well.
    private static func kindOfHeader(_ header: String) -> FileKind {
        let words = header.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
        let plain = Array((words.count == 3 ? String(words[2]) : "").replacingOccurrences(of: "\"", with: "").utf8)
        func text(_ range: Range<Int>) -> String { String(decoding: plain[range], as: UTF8.self) }
        let names: [String]
        if let at = plain.lastRange(of: Array(" b/".utf8)) {
            let old = text(0..<at.lowerBound)
            names = [old.hasPrefix("a/") ? String(old.dropFirst(2)) : old, text(at.upperBound..<plain.count)]
        } else if plain.count % 2 == 1, plain[..<(plain.count / 2)] == plain[(plain.count / 2 + 1)...] {
            // Without the prefixes, the same name twice.
            names = [text(0..<(plain.count / 2))]
        } else {
            names = [text(0..<plain.count)]
        }
        let kinds = names.map(self.kind(of:))
        return kinds.contains(.secret) ? .secret : kinds.last ?? .text
    }

    private static let lockFiles: Set = [
        "package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb", "deno.lock", "cargo.lock", "go.sum",
        "go.work.sum", "gemfile.lock", "composer.lock", "poetry.lock", "uv.lock", "pipfile.lock", "pdm.lock", "pixi.lock", "podfile.lock",
        "package.resolved", "cartfile.resolved", "pubspec.lock", "packages.lock.json", "gradle.lockfile", "flake.lock", "mix.lock", "conan.lock",
        ".terraform.lock.hcl",
    ]
    private static let secretNames: Set = [
        ".env", ".netrc", "_netrc", ".pgpass", ".htpasswd", ".git-credentials", ".dockercfg", ".pypirc", "kubeconfig", "serviceaccountkey.json",
    ]
    private static let secretEndings = [".env", ".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".ppk", ".tfstate"]
    private static let secretFolders: Set = [".ssh", ".aws", ".gnupg", ".kube", ".azure", ".gcloud"]
    private static let templateEndings = [".example", ".sample", ".template", ".tmpl", ".dist"]
    /// Files that hold data, for the names that say what is in them: `credentials.json`, but not `credentials.ts`.
    private static let dataEndings: Set = ["", "json", "yml", "yaml", "toml", "ini", "xml", "properties", "txt", "csv", "env", "conf", "cfg", "plist"]
    private static let settingsEndings: Set = [
        "yml", "yaml", "properties", "ini", "toml", "conf", "cfg", "cnf", "config", "env", "sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "tf",
        "tfvars", "hcl", "service",
    ]

    static func kind(of path: String) -> FileKind {
        let parts = path.lowercased().split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        let name = parts.last ?? "", folders = parts.dropLast()
        if lockFiles.contains(name) { return .lock }
        // A template shows which values there are, not what they are; what looks like one is still taken out line by line.
        if let ending = templateEndings.first(where: name.hasSuffix) {
            let other = kind(of: String(name.dropLast(ending.count)))
            return other == .secret ? .settings : other
        }
        var stem = name, ending = ""
        if let dot = name.lastIndex(of: "."), dot != name.startIndex {
            stem = String(name[..<dot])
            ending = String(name[name.index(after: dot)...])
        }
        let isPrivateKey = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(where: name.hasPrefix) && ending != "pub"
        let isNamed = ["credentials", "secrets", "secret", "client_secret"].contains(stem) && dataEndings.contains(ending)
            || (stem.hasPrefix("client_secret") || stem.hasPrefix("service-account")) && ending == "json"
        if secretNames.contains(name) || name.hasPrefix(".env.") || secretEndings.contains(where: name.hasSuffix) || isPrivateKey || isNamed
            || folders.contains(where: secretFolders.contains) || folders.last?.hasSuffix(".docker") == true && name == "config.json" {
            return .secret
        }
        switch ending {
        case "md", "markdown", "txt", "rst", "adoc": return .text
        // Dockerfile, Makefile, .npmrc.
        case "": return .settings
        default: return settingsEndings.contains(ending) ? .settings : .code
        }
    }

    // MARK: - Lines

    /// Inside a private key: from its BEGIN line to its END line.
    private struct KeyBlock {
        var isOpen = false
        /// Where the lines of nothing but Base64 before this one start in the output: what comes before an END line whose
        /// BEGIN is not in the hunk.
        var run: Int?
    }

    private static let begin = Array("-----BEGIN ".utf8), end = Array("-----END ".utf8), dashes = Array("-----".utf8)
    private static let privateKey = Array("PRIVATE KEY".utf8)
    private static let gap = Array(leftOut.utf8)

    private static func push(_ line: ArraySlice<UInt8>, to out: inout [UInt8], hasMark: Bool, kind: FileKind, key: inout KeyBlock) {
        var body = line
        if body.last == newline { body.removeLast() }
        if body.last == UInt8(ascii: "\r") { body.removeLast() }
        let lineEnd = line[body.endIndex...]
        // The column that says whether the line was added.
        let mark = hasMark ? body.prefix(1) : body.prefix(0)
        let text = Array(body.dropFirst(mark.count))
        func leave() { out += mark; out += gap; out += lineEnd }
        func keep() { out += body; out += lineEnd }

        // Most lines have no dashes in a row.
        let hasDashes = text.firstRange(of: dashes) != nil
        let begins = hasDashes ? text.firstRange(of: begin).flatMap { text[$0.lowerBound...].firstRange(of: privateKey) == nil ? nil : $0 } : nil
        let ends = hasDashes ? text.firstRange(of: end).flatMap { text[$0.lowerBound...].firstRange(of: privateKey) == nil ? nil : $0 } : nil
        if key.isOpen {
            key.isOpen = ends == nil
            return ends == nil ? leave() : keep()
        }
        if ends != nil, begins == nil, let start = key.run {
            let lines = out[start...].reduce(0) { $1 == newline ? $0 + 1 : $0 }
            out.removeSubrange(start...)
            for _ in 0..<lines { out += mark; out += gap; out.append(newline) }
            key.run = nil
            return keep()
        }
        if isBase64(text) {
            key.run = key.run ?? out.count
            // A long line of nothing else is data whatever it is.
            if text.count(where: { !isBlank($0) }) >= 60 { return leave() }
        } else {
            key.run = nil
        }
        if let begins {
            // From here on, or up to the END on the same line, as in a JSON string.
            let headerEnd = text[begins.upperBound...].firstRange(of: dashes)?.upperBound ?? text.count
            out += mark
            out += text[..<headerEnd]
            if let ends, ends.lowerBound >= headerEnd {
                out += gap
                out += text[ends.lowerBound...]
            } else {
                key.isOpen = true
                if !text[headerEnd...].allSatisfy(isBlank) { out += gap }
            }
            out += lineEnd
            return
        }
        out += mark
        var at = 0
        for range in secrets(in: text, kind: kind) {
            out += text[at..<range.lowerBound]
            out += gap
            at = range.upperBound
        }
        out += text[at...]
        out += lineEnd
    }

    /// Nothing but Base64, blanks around it aside.
    private static func isBase64(_ text: [UInt8]) -> Bool {
        guard let first = text.firstIndex(where: { !isBlank($0) }), let last = text.lastIndex(where: { !isBlank($0) }), last - first >= 3 else { return false }
        return text[first...last].allSatisfy { isAlphanumeric($0) || $0 == UInt8(ascii: "+") || $0 == UInt8(ascii: "/") || $0 == UInt8(ascii: "=") }
    }

    /// Where a line has secrets, in order and apart.
    private static func secrets(in b: [UInt8], kind: FileKind) -> [Range<Int>] {
        var found: [Range<Int>] = []
        var i = 0
        while i < b.count {
            let c = b[i]
            // The letter of an escape in a string (`\n`) is no part of the word after it.
            if c == UInt8(ascii: "\\") {
                i += i + 1 < b.count && [UInt8(ascii: "n"), UInt8(ascii: "t"), UInt8(ascii: "r")].contains(b[i + 1]) ? 2 : 1
                continue
            }
            if isWord(c) {
                let end = run(b, i, isWord)
                // A word followed by a dot may go on after it.
                let long = end < b.count && b[end] == UInt8(ascii: ".") ? run(b, i) { isWord($0) || $0 == UInt8(ascii: ".") } : end
                // Nothing shorter is a key, or announces one.
                if long - i >= 5 {
                    let word = string(b, i..<end)
                    if isKnownToken(word) {
                        found.append(i..<end)
                    } else if long > end, isDottedToken(string(b, i..<long)) {
                        found.append(i..<long)
                        i = long
                        continue
                    } else if end - i <= 6, ["bearer", "basic"].contains(word.lowercased()), let value = authorization(b, from: end) {
                        found.append(value)
                    }
                }
                i = end
                continue
            }
            let value: Range<Int>?
            switch c {
            case UInt8(ascii: ":") where b[i...].starts(with: [UInt8(ascii: ":"), UInt8(ascii: "/"), UInt8(ascii: "/")]):
                value = urlPassword(b, from: i + 3)
            case UInt8(ascii: ":"), UInt8(ascii: "="): value = assigned(b, at: i, kind: kind)
            case UInt8(ascii: ">"): value = element(b, at: i)
            default: value = nil
            }
            if let value { found.append(value) }
            i += 1
        }
        guard found.count > 1 else { return found }
        found.sort { ($0.lowerBound, $0.upperBound) < ($1.lowerBound, $1.upperBound) }
        var apart: [Range<Int>] = []
        for range in found {
            if let last = apart.last, range.lowerBound < last.upperBound {
                apart[apart.count - 1] = last.lowerBound..<max(last.upperBound, range.upperBound)
            } else {
                apart.append(range)
            }
        }
        return apart
    }

    private static func string(_ b: [UInt8], _ range: Range<Int>) -> String { String(decoding: b[range], as: UTF8.self) }

    private static func isBlank(_ c: UInt8) -> Bool { c == 0x20 || (0x09...0x0D).contains(c) }
    private static func isDigit(_ c: UInt8) -> Bool { (0x30...0x39).contains(c) }
    private static func isAlphanumeric(_ c: UInt8) -> Bool { isDigit(c) || (0x41...0x5A).contains(c) || (0x61...0x7A).contains(c) }
    private static func isGraphic(_ c: UInt8) -> Bool { (0x21...0x7E).contains(c) }
    private static func isWord(_ c: UInt8) -> Bool { isAlphanumeric(c) || c == UInt8(ascii: "_") || c == UInt8(ascii: "-") }

    /// The end of the run of `of` that starts at `from`.
    private static func run(_ b: [UInt8], _ from: Int, _ of: (UInt8) -> Bool) -> Int {
        var end = from
        while end < b.count, of(b[end]) { end += 1 }
        return end
    }

    /// The keys of services that mark theirs with how they start, and how much follows at the least.
    private static let prefixes: [(String, Int)] = [
        ("ghp_", 36), ("gho_", 36), ("ghu_", 36), ("ghs_", 36), ("ghr_", 36), ("github_pat_", 22), ("glpat-", 20), ("sk-", 20), ("sk_live_", 10),
        ("sk_test_", 10), ("rk_live_", 10), ("rk_test_", 10), ("whsec_", 20), ("xoxa-", 10), ("xoxb-", 10), ("xoxo-", 10), ("xoxp-", 10),
        ("xoxr-", 10), ("xoxs-", 10), ("xapp-", 10), ("AIza", 35), ("GOCSPX-", 20), ("npm_", 36), ("pypi-", 50), ("hf_", 30), ("dop_v1_", 60),
        ("shpat_", 32),
    ]

    private static func isKnownToken(_ word: String) -> Bool {
        let count = word.utf8.count
        guard count >= 13 else { return false }
        // Amazon, Alibaba Cloud and Tencent Cloud.
        if count == 20, ["AKIA", "ASIA", "AGPA", "AIDA", "AROA", "ANPA"].contains(where: word.hasPrefix),
           word.utf8.allSatisfy({ isDigit($0) || (0x41...0x5A).contains($0) }) { return true }
        if count >= 16, word.hasPrefix("LTAI") || word.hasPrefix("AKID"), word.utf8.allSatisfy(isAlphanumeric) { return true }
        return prefixes.contains { prefix, least in
            count - prefix.utf8.count >= least && word.hasPrefix(prefix) && word.utf8.dropFirst(prefix.utf8.count).contains(where: isDigit)
        }
    }

    /// A JSON Web Token, or a SendGrid or Google access token: words with dots between.
    private static func isDottedToken(_ text: String) -> Bool {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        let sizes = parts.map(\.utf8.count)
        guard parts.count >= 2 else { return false }
        switch parts[0] {
        case "SG": return parts.count >= 3 && sizes[1] >= 16 && sizes[2] >= 20
        case "ya29": return sizes[1] >= 20
        default: return parts[0].hasPrefix("eyJ") && sizes[0] >= 10 && sizes[1] >= 10
        }
    }

    /// What follows `Bearer` or `Basic`, which end at `from`.
    private static func authorization(_ b: [UInt8], from: Int) -> Range<Int>? {
        let start = run(b, from) { $0 == 0x20 }
        let end = run(b, start) { isWord($0) || ".~+/=".utf8.contains($0) }
        guard start > from, end - start >= 16 else { return nil }
        let isSure = b[start..<end].contains(where: isDigit) || string(b, 0..<from).lowercased().contains("authorization")
        return isSure && !isPlaceholder(string(b, start..<end)) ? start..<end : nil
    }

    /// The password of `user:password@host` after a `://`, which ends at `from`.
    private static func urlPassword(_ b: [UInt8], from: Int) -> Range<Int>? {
        let end = run(b, from) { !isBlank($0) && !"/\"'`<>".utf8.contains($0) }
        guard let at = b[from..<end].lastIndex(of: UInt8(ascii: "@")), let colon = b[from..<at].firstIndex(of: UInt8(ascii: ":")),
              colon + 1 < at, !isPlaceholder(string(b, (colon + 1)..<at)) else { return nil }
        return (colon + 1)..<at
    }

    /// Names of what is secret, as the end of a name without its `_`, `-` and `.`.
    private static let secretWords = [
        "password", "passwd", "pwd", "passphrase", "secret", "token", "apikey", "accesskey", "secretkey", "privatekey", "authkey", "encryptionkey",
        "signingkey", "sessionkey", "masterkey", "accountkey", "sharedkey", "appkey", "secretaccesskey",
    ]

    private static func bareName(_ name: String) -> String {
        var plain = name.utf8.filter(isAlphanumeric)
        while let last = plain.last, isDigit(last) { plain.removeLast() }
        return String(decoding: plain, as: UTF8.self).lowercased()
    }

    private static func namesASecret(_ name: String) -> Bool {
        guard name.utf8.count >= 3 else { return false }
        let bare = bareName(name)
        return secretWords.contains(where: bare.hasSuffix)
    }

    /// Something in the place of a secret: `your-api-key`, `xxxx`, `${TOKEN}`, `<password>`, or the word itself.
    private static func isPlaceholder(_ value: String) -> Bool {
        guard let first = value.utf8.first else { return true }
        if "$%<{*".utf8.contains(first) || value.utf8.allSatisfy({ $0 == first }) { return true }
        let lower = value.lowercased()
        if ["xxx", "***", "...", "example", "placeholder", "changeme", "change-me", "change_me", "dummy", "${", "{{", "#{", "$(", "your-", "your_"]
            .contains(where: lower.contains) { return true }
        if ["op://", "vault:", "env:", "file:"].contains(where: lower.hasPrefix) { return true }
        let bare = bareName(value)
        return secretWords.contains(bare) || bare.hasPrefix("your") && namesASecret(bare)
    }

    /// The name that ends right before `at` (spaces and a closing quote between), and where it starts.
    private static func name(in b: [UInt8], before at: Int) -> Range<Int> {
        var end = at
        while end > 0, b[end - 1] == 0x20 { end -= 1 }
        if end > 0, "\"'`".utf8.contains(b[end - 1]) {
            end -= 1
            if end > 0, b[end - 1] == UInt8(ascii: "\\") { end -= 1 }
        }
        var start = end
        while start > 0, isWord(b[start - 1]) || b[start - 1] == UInt8(ascii: ".") { start -= 1 }
        return start..<end
    }

    /// The value given to a name of a secret by the `:` or `=` at `at`.
    private static func assigned(_ b: [UInt8], at: Int, kind: FileKind) -> Range<Int>? {
        // `==`, `=>`, `:=`: looked at once, from the first.
        if at > 0, "=:!".utf8.contains(b[at - 1]) { return nil }
        var name = name(in: b, before: at)
        if !namesASecret(string(b, name)) {
            guard let other = otherName(b, at: at, near: name) else { return nil }
            name = other
        }
        let from = run(b, at) { ":=>".utf8.contains($0) }
        var start = run(b, from) { $0 == 0x20 }
        // r"…", b"…", @"…"
        if start + 1 < b.count, "rbfu@".utf8.contains(b[start]), "\"'".utf8.contains(b[start + 1]) { start += 1 }
        if start < b.count, b[start] == UInt8(ascii: "\\") { start += 1 }
        guard start < b.count else { return nil }
        let quote = b[start]
        if "\"'`".utf8.contains(quote) {
            start += 1
            var end = start
            while end < b.count, b[end] != quote {
                end += b[end] == UInt8(ascii: "\\") && !(end + 1 < b.count && b[end + 1] == quote) ? 2 : 1
            }
            end = min(end, b.count)
            // The quote of a string in a string.
            if end > start, end < b.count, b[end - 1] == UInt8(ascii: "\\") { end -= 1 }
            guard end - start >= 4, b[start..<end].allSatisfy(isGraphic), !isPlaceholder(string(b, start..<end)) else { return nil }
            return start..<end
        }
        // In code a value without quotes is an expression, but for `;Password=…;` and `?token=…` inside a string.
        let isInside = name.lowerBound > 0 && ";?&".utf8.contains(b[name.lowerBound - 1])
        let stands = kind == .settings || kind == .text && b[at] == UInt8(ascii: "=")
        return isInside || stands ? bareValue(b, from: start, name: string(b, name)) : nil
    }

    /// Where the name is not right before the `=`: `password: String = `, `password string = `, `name="password" value=`.
    private static func otherName(_ b: [UInt8], at: Int, near: Range<Int>) -> Range<Int>? {
        guard b[at] == UInt8(ascii: "="), !near.isEmpty else { return nil }
        if string(b, near).lowercased() == "value" {
            let before = b[max(0, near.lowerBound - 200)..<near.lowerBound]
            let named = [before.lastRange(of: Array("name=".utf8)), before.lastRange(of: Array("key=".utf8))].compactMap { $0?.lowerBound }.max()
            guard let named else { return nil }
            let quoted = before[named...].split(omittingEmptySubsequences: false) { "\"'".utf8.contains($0) }
            return quoted.count > 1 && namesASecret(String(decoding: quoted[1], as: UTF8.self)) ? near : nil
        }
        // Over a type, with `&`, `?` or `[]` on it.
        var end = near.lowerBound
        while end > 0, "&?[]<>*".utf8.contains(b[end - 1]) { end -= 1 }
        let isSpaced = end > 0 && b[end - 1] == 0x20
        while end > 0, b[end - 1] == 0x20 { end -= 1 }
        if end > 0, b[end - 1] == UInt8(ascii: ":") { end -= 1 } else if !isSpaced { return nil }
        let name = name(in: b, before: end)
        return namesASecret(string(b, name)) ? name : nil
    }

    /// A value without quotes, unless it is a reference, a switch, a permission or a small number.
    private static func bareValue(_ b: [UInt8], from start: Int, name: String) -> Range<Int>? {
        let end = run(b, start) { isGraphic($0) && !"\"'`,;&#)}]<\\".utf8.contains($0) }
        guard end - start >= 4, !"!|>([@".utf8.contains(b[start]) else { return nil }
        let value = string(b, start..<end)
        if isPlaceholder(value) || ["true", "false", "null", "none", "read", "write"].contains(value.lowercased()) { return nil }
        if end - start < 6, b[start..<end].allSatisfy(isDigit) { return nil }
        // The shell's own folder, and files that hold a secret.
        if value.hasPrefix("./") || value.hasPrefix("~/") || value.hasPrefix("/") && value.dropFirst().contains("/") && bareName(name).hasSuffix("pwd") {
            return nil
        }
        // A call or a property, where a script is code.
        return value.contains("(") ? nil : start..<end
    }

    /// What an element of a secret's name holds, `<password>…</password>`; its first tag ends at `at`.
    private static func element(_ b: [UInt8], at: Int) -> Range<Int>? {
        let name = name(in: b, before: at)
        guard !name.isEmpty, name.upperBound == at, name.lowerBound > 0, b[name.lowerBound - 1] == UInt8(ascii: "<"),
              namesASecret(string(b, name)), let close = b[(at + 1)...].firstRange(of: Array("</".utf8)),
              let value = bareValue(b, from: at + 1, name: string(b, name)), value.upperBound == close.lowerBound else { return nil }
        return value
    }
}

private extension Collection where Element == UInt8, Index == Int {
    func lastRange(of other: [UInt8]) -> Range<Int>? {
        guard count >= other.count else { return nil }
        var at = endIndex - other.count
        while at >= startIndex {
            if self[at..<(at + other.count)].elementsEqual(other) { return at..<(at + other.count) }
            at -= 1
        }
        return nil
    }
}
