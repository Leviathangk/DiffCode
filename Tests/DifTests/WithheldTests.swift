import XCTest
@testable import DifKit

/// What an AI is not shown of a diff (#149). `withheld.rs` is tested on the same lines.
final class WithheldTests: XCTestCase {
    private let random = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8s9T0"

    private func line(_ file: String, _ text: String) -> String {
        let head = "diff --git a/\(file) b/\(file)\nindex 1111111..2222222 100644\n--- a/\(file)\n+++ b/\(file)\n@@ -1 +1,2 @@\n+"
        let out = Withheld.fromDiff(head + text + "\n")
        return out.hasPrefix(head) ? String(out.dropFirst(head.count).dropLast()) : out
    }

    /// `«…»` around what is left out.
    private func check(_ file: String, _ marked: String, at place: UInt = #line) {
        let given = marked.replacingOccurrences(of: "[«»]", with: "", options: .regularExpression)
        let wanted = marked.replacingOccurrences(of: "«[^»]*»", with: Withheld.leftOut, options: .regularExpression)
        XCTAssertEqual(line(file, given), wanted, "\(file): \(given)", line: place)
    }

    func testTokensAreKnownByHowTheyStart() {
        for (prefix, rest) in [
            ("ghp_", random), ("github_pat_", random), ("glpat-", random), ("sk-", random), ("sk-ant-api03-", random), ("sk_live_", random),
            ("xoxb-", "123456789012-abcdefABCDEF"), ("AIza", random), ("GOCSPX-", random), ("npm_", random), ("hf_", random),
            ("AKIA", "ABCDEFGH23456789"), ("LTAI", "5tAbCdEfGhIjKlMn"), ("AKID", "z8krbsJ5yKBZQpn74WFkmLPx3"),
        ] {
            // Put together here, so that no line of this file looks like a key to what scans the repository.
            check("src/app.js", "call(\"«\(prefix + rest)»\")")
            check("notes.md", "use «\(prefix + rest)», then")
        }
        check("src/app.js", "send(\"«eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.\(random)»\")")
        check("src/app.js", "send(\"line\\n«\("ghp_" + random)»\")")
        // Words that only start alike.
        for plain in ["task-list-item-with-a-long-name-2", "npm_config_registry", "sk-loading-indicator-wrapper", "AKIA", "ghp_short1", "eyJust.a.name"] {
            check("src/app.js", "call(\"\(plain)\")")
        }
    }

    func testHeadersAndAddressesLoseTheirPassword() {
        check("a.go", "req.Header.Set(\"Authorization\", \"Bearer «abcdefghijklmnop123»\")")
        check("a.go", "\"Authorization: Basic «dXNlcjpwYXNzd29yZA==»\"")
        check("a.md", "Basic understanding-of-everything is enough")
        check("a.py", "db = connect(\"postgres://admin:«hunter22»@db.example.com/shop\")")
        check("a.py", "db = connect(\"postgres://admin:${PASSWORD}@db.example.com/shop\")")
        check("a.md", "See https://example.com:8080/a@b and git@github.com:me/repo.git")
        check("a.js", "get(`https://api.example.com/v1?token=«9f8e7d6c5b»&page=2`)")
        check("a.cs", "\"Server=db;User Id=sa;Password=«Str0ngPass»;\"")
    }

    func testValuesGivenToASecretsNameAreLeftOut() {
        for text in [
            "const apiKey = \"«9f8e7d6c5b4a»\";", "password: '«hunter22»',", "\"client_secret\": \"«9f8e7d6c5b4a»\",", "DB_PASSWORD := \"«hunter22»\"",
            "let password: String = \"«hunter22»\"", "const token string = \"«9f8e7d6c5b4a»\"", "let secret: &str = \"«9f8e7d6c5b4a»\";",
            "body = \"{\\\"password\\\":\\\"«hunter22»\\\"}\"", "<password>«hunter22»</password>", "<add key=\"ApiKey\" value=\"«9f8e7d6c5b4a»\" />",
            "if (token == \"«9f8e7d6c5b4a»\") {", "password1 = b\"«hunter22»\"",
        ] {
            check("src/app.ts", text)
        }
        // Code, labels, names and stand-ins stay: they say what the change is.
        for text in [
            "const token = getToken(user1);", "password = os.Getenv(\"DB_PASSWORD\")", "token: string;", "\"password\": \"密码\",",
            "placeholder: \"password\"", "password: \"Enter your password\"", "apiKey: \"your-api-key\"", "secret = \"xxxxxxxx\"",
            "token = \"${TOKEN}\"", "password = \"<password>\"", "max_tokens = \"4096\"", "credentials: \"include\"", "tokenizer = \"cl100k\"",
            "password = process.env.PASSWORD1", "secretName: \"tls-cert1\"", "Label(\"Password:\")", "password = \"\"",
        ] {
            check("src/app.ts", text)
        }
    }

    func testSettingsHaveValuesWithoutQuotes() {
        for file in ["config/app.yml", "app.properties", "deploy.sh", "Dockerfile", ".npmrc", ".env.example"] {
            check(file, "DB_PASSWORD=«hunter22»")
            check(file, "api.token: «9f8e7d6c5b4a»")
            for text in ["password: ${DB_PASSWORD}", "password: {{ .Values.password }}", "token: true", "id-token: write", "PASSWORD=", "PWD=/home/me/work", "token_ttl: 3600"] {
                check(file, text)
            }
        }
        check(".npmrc", "//registry.npmjs.org/:_authToken=«9f8e7d6c5b4a»")
        check("readme.md", "Run with API_KEY=«9f8e7d6c5b4a» set")
        check("readme.md", "The token: required to sign in")
    }

    func testPrivateKeysAreLeftOutLineByLine() {
        let begin = "-----BEGIN RSA PRIVATE" + " KEY-----", end = "-----END RSA PRIVATE" + " KEY-----"
        let long = String(repeating: "MIIEowIBAAKCAQEA", count: 4)
        func diff(_ lines: String...) -> String { "diff --git a/a.txt b/a.txt\n@@ -1 +1,9 @@\n" + lines.joined(separator: "\n") + "\n" }
        XCTAssertEqual(Withheld.fromDiff(diff("+before", "+" + begin, "+" + long, "+c2hvcnQ=", "+" + end, "+after1")),
                       diff("+before", "+" + begin, "+[left out]", "+[left out]", "+" + end, "+after1"))
        // Only the end of one in the hunk.
        XCTAssertEqual(Withheld.fromDiff(diff(" c2hvcnQ1", "-c2hvcnQ=", " " + end, "+after")), diff(" [left out]", " [left out]", " " + end, "+after"))
        // A key that starts in one hunk does not swallow the next.
        XCTAssertEqual(Withheld.fromDiff(diff("+" + begin, "+c2hvcnQ=", "@@ -9 +9 @@", "+after")),
                       diff("+" + begin, "+[left out]", "@@ -9 +9 @@", "+after"))
        check("a.json", "\"key\": \"\(begin)«\\nMIIE\\n»\(end)\\n\"")
    }

    func testFilesThatHoldSecretsAndLockFilesKeepOnlyTheirNames() {
        let kinds: [(String, Withheld.FileKind)] = [
            (".env", .secret), ("app/.env.production", .secret), ("certs/server.pem", .secret), ("deploy/id_rsa", .secret),
            ("id_ed25519.pub", .code), ("home/.ssh/config", .secret), (".aws/credentials", .secret),
            ("config/credentials.json", .secret), ("src/credentials.ts", .code), ("secrets.yaml", .secret),
            (".env.example", .settings), ("secrets.yaml.sample", .settings), ("package-lock.json", .lock),
            ("a/Cargo.lock", .lock), ("src/main.rs", .code), ("README.md", .text), ("Makefile", .settings),
        ]
        for (path, kind) in kinds { XCTAssertEqual(Withheld.kind(of: path), kind, path) }
        func section(_ a: String, _ b: String, _ body: String) -> String {
            "diff --git a/\(a) b/\(b)\nindex 1111111..2222222 100644\n--- a/\(a)\n+++ b/\(b)\n" + body
        }
        let body = "@@ -1,2 +1,3 @@\n context\n-old=1\n+new=2\n+more=3\n", plain = section("a.txt", "a.txt", "@@ -1 +1 @@\n-x\n+y\n")
        let secret = "[+2 -1 lines left out: the file may hold secrets]\n"
        let wanted = section(".env", ".env", secret) + plain + section("go.sum", "go.sum", "[+2 -1 lines left out: a lock file]\n")
        XCTAssertEqual(Withheld.fromDiff(section(".env", ".env", body) + plain + section("go.sum", "go.sum", body)), wanted)
        XCTAssertTrue(Withheld.isMarked(wanted))
        XCTAssertFalse(Withheld.isMarked(plain))
        // Renamed away from such a name: its lines are still the old file's.
        XCTAssertEqual(Withheld.fromDiff(section(".env", "settings.txt", body)), section(".env", "settings.txt", secret))
        // A name git quotes, and one with a space.
        let quoted = "diff --git \"a/\\346\\226\\207/.env\" \"b/\\346\\226\\207/.env\"\n@@ -1 +1 @@\n-a\n+b\n"
        XCTAssertTrue(Withheld.fromDiff(quoted).hasSuffix("[+1 -1 lines left out: the file may hold secrets]\n"))
        XCTAssertTrue(Withheld.fromDiff(section("my app/.env", "my app/.env", body)).hasSuffix(secret))
    }

    /// `git show` of a commit, and the diffs of several repositories one after the other.
    func testWhatIsAroundTheFilesStays() {
        let start = "commit 1234567\nAuthor: Test Author <test@example.com>\n\n    Rotate ", stat = "\n\n .env | 2 +-\n\ndiff --git a/.env b/.env\n"
        XCTAssertEqual(Withheld.fromDiff(start + "ghp_" + random + stat + "@@ -1 +1 @@\n-A=1\n+A=2\n"),
                       start + "[left out]" + stat + "[+1 -1 lines left out: the file may hold secrets]\n")
        let two = "Repository api:\n\ndiff --git a/.env b/.env\n@@ -1 +1 @@\n-A=1\n+A=2\n\nRepository web:\n\ndiff --git a/a.js b/a.js\n@@ -1 +1 @@\n-x\n+y\n"
        XCTAssertEqual(Withheld.fromDiff(two), two.replacingOccurrences(of: "@@ -1 +1 @@\n-A=1\n+A=2\n",
                                                                        with: "[+1 -1 lines left out: the file may hold secrets]\n"))
        XCTAssertEqual(Withheld.fromDiff(""), "")
    }

    func testAPromptSaysThatSomethingWasLeftOut() {
        let token = "ghp_" + random
        let diff = Withheld.fromDiff("diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-x\n+call(\"\(token)\")\n")
        for prompt in [AICommand.messagePrompt(diff: diff, recent: [], chinese: false), AICommand.reviewPrompt(commit: diff, chinese: false)] {
            XCTAssertTrue(prompt.contains("DiffCode took keys, passwords"))
            XCTAssertFalse(prompt.contains(token))
        }
        XCTAssertFalse(AICommand.messagePrompt(diff: "d\n", recent: [], chinese: false).contains("DiffCode took"))
    }
}
