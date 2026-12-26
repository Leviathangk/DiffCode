import XCTest
@testable import DifKit

/// The Log by author (#58): who wrote what it lists, and listing one author's commits.
final class LogAuthorTests: XCTestCase {
    private var root: URL!
    private let fm = FileManager.default

    override func setUp() async throws {
        root = fm.temporaryDirectory.appendingPathComponent("dif-log-authors-\(UUID().uuidString)")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try git("init", "-q", "-b", "main")
        try git("config", "user.name", "Test Author")
        try git("config", "user.email", "test@example.com")
        try git("config", "commit.gpgsign", "false")
    }

    override func tearDown() async throws {
        try? fm.removeItem(at: root)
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

    private func commit(_ message: String, by author: String? = nil) throws {
        let file = root.appendingPathComponent("notes.txt")
        let old = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        try Data((old + message + "\n").utf8).write(to: file)
        try git("add", "-A")
        if let author {
            try git("commit", "-q", "-m", message, "--author=\(author)")
        } else {
            try git("commit", "-q", "-m", message)
        }
    }

    func testShortlogIsReadMostCommitsFirst() {
        let authors = Git.parseShortlog("     3\tAda Lovelace <ada@example.com>\n     5\tTest Author <test@example.com>\n     1\tNo Address\n")
        XCTAssertEqual(authors.map(\.name), ["Test Author", "Ada Lovelace", "No Address"])
        XCTAssertEqual(authors.map(\.commits), [5, 3, 1])
        XCTAssertEqual(authors[1].email, "ada@example.com")
        XCTAssertEqual(authors[2].email, "")
    }

    func testAnAuthorIsMatchedByAddressOrByName() {
        let ada = LogAuthor(name: "Ada Lovelace", email: "ada@example.com")
        XCTAssertEqual(ada.pattern, "<ada@example.com>")
        XCTAssertEqual(ada.logArguments, ["--fixed-strings", "--author=<ada@example.com>"])
        XCTAssertEqual(LogAuthor(name: "No Address", email: "").pattern, "No Address <")
        XCTAssertTrue(ada.isSame(as: LogAuthor(name: "Ada L.", email: "ADA@example.com")))
        XCTAssertFalse(ada.isSame(as: LogAuthor(name: "Ada Lovelace", email: "ada@example.org")))
    }

    func testTheLogListsOneAuthorsCommitsAndSearchesOnlyThose() async throws {
        try commit("Start the notes")
        try commit("Add a reading list", by: "Ada Lovelace <ada@example.com>")
        try commit("Fix the reading list", by: "Ada Lovelace <ada@example.com>")
        try commit("Fix the sync", by: "Grace Hopper <grace@example.com>")

        let authors = await Git.logAuthors(in: root, scope: [])
        XCTAssertEqual(authors.map(\.name), ["Ada Lovelace", "Grace Hopper", "Test Author"])
        XCTAssertEqual(authors.first?.commits, 2)
        let me = await Git.identity(in: root)
        XCTAssertEqual(me?.email, "test@example.com")

        let ada = try XCTUnwrap(authors.first)
        let hers = try await Git.log(in: root, skip: 0, limit: 50, query: "", author: ada)
        XCTAssertEqual(hers.map(\.subject), ["Fix the reading list", "Add a reading list"])
        // A search with an author picked looks in their commits only, and no longer adds other authors' by name.
        let fixes = try await Git.log(in: root, skip: 0, limit: 50, query: "fix", author: ada)
        XCTAssertEqual(fixes.map(\.subject), ["Fix the reading list"])
        let byName = try await Git.log(in: root, skip: 0, limit: 50, query: "Grace", author: ada)
        XCTAssertEqual(byName, [])
        let mine = try await Git.log(in: root, skip: 0, limit: 50, query: "", author: me)
        XCTAssertEqual(mine.map(\.subject), ["Start the notes"])
    }

    func testTheGraphSearchLooksInMessagesAuthorsAndHashes() async throws {
        try commit("Add the cart page")
        try commit("Fix rounding\n\nThe total was off by a cent in the checkout.", by: "Ada Lovelace <ada@example.com>")
        try commit("Tidy up")
        let all = try await Git.graphHistory(in: root, scope: [], limit: 100)
        XCTAssertEqual(all.map(\.subject), ["Tidy up", "Fix rounding", "Add the cart page"])
        // The whole message is read, for the search to look in.
        XCTAssertEqual(all[1].body, "The total was off by a cent in the checkout.")
        func found(_ needle: String, _ author: LogAuthor? = nil) -> [String] {
            all.filter { GitGraphModel.matches($0, needle: needle, author: author) }.map(\.subject)
        }
        XCTAssertEqual(found("CHECKOUT"), ["Fix rounding"])
        XCTAssertEqual(found("cart"), ["Add the cart page"])
        XCTAssertEqual(found("lovelace"), ["Fix rounding"])
        XCTAssertEqual(found("ada@example"), ["Fix rounding"])
        XCTAssertEqual(found(String(all[2].hash.prefix(6))), ["Add the cart page"])
        let ada = LogAuthor(name: "Ada Lovelace", email: "ADA@example.com")
        XCTAssertEqual(found("", ada), ["Fix rounding"])
        XCTAssertEqual(found("tidy", ada), [])
        XCTAssertEqual(found("", LogAuthor(name: "Test Author", email: "")), ["Tidy up", "Add the cart page"])
    }
}

/// A commit's card (#55) and the staged marks in the commit list (#57).
final class CommitCardAndStagedMarkTests: XCTestCase {
    func testTheCardsTitleIsTheFirstLineAndTheRestItsBody() {
        func split(_ message: String) -> [String] {
            let (title, body) = CommitMessage.titleAndBody(of: message)
            return [title, body]
        }
        XCTAssertEqual(split("Subject only\n"), ["Subject only", ""])
        XCTAssertEqual(split("Subject\n\nFirst line\n\n- a point\n"), ["Subject", "First line\n\n- a point"])
        XCTAssertEqual(split("Subject\r\n\r\nWindows lines\r\n"), ["Subject", "Windows lines"])
        // No blank line after the title (#129): git's subject would be the whole first paragraph.
        let message = "perf(net): faster checks\n1. Driver layer\n   - reuse the TCP check\n   - split UDP and TCP\n2. IP layer\n\nResults:\n- 12 packets"
        XCTAssertEqual(split(message), ["perf(net): faster checks",
                                        "1. Driver layer\n   - reuse the TCP check\n   - split UDP and TCP\n2. IP layer\n\nResults:\n- 12 packets"])
        // The body's first line keeps its indentation; blank lines with spaces in them go too.
        XCTAssertEqual(split("Title\n  \n\n    indented\n"), ["Title", "    indented"])
        XCTAssertEqual(split("Title\n \n\t\n"), ["Title", ""])
        XCTAssertEqual(split(""), ["", ""])
    }

    func testOnlyWhatTheIndexHoldsIsMarked() {
        func change(_ kind: FileChange.Kind, _ x: Character, _ y: Character) -> FileChange {
            var c = FileChange(path: "a.txt", kind: kind)
            c.indexState = x
            c.worktreeState = y
            return c
        }
        XCTAssertEqual(change(.modified, "M", " ").indexShare, .all)
        XCTAssertEqual(change(.added, "A", " ").indexShare, .all)
        XCTAssertEqual(change(.modified, "M", "M").indexShare, .part)
        XCTAssertEqual(change(.modified, "A", "M").indexShare, .part)
        XCTAssertNil(change(.modified, " ", "M").indexShare)
        XCTAssertNil(change(.untracked, "?", "?").indexShare)
        XCTAssertNil(change(.conflicted, "U", "U").indexShare)
        // The staging-area mode's halves have a list of their own.
        var staged = change(.modified, "M", " ")
        staged.stage = .staged
        XCTAssertNil(staged.indexShare)
    }
}

@MainActor
final class TooltipDelayTests: XCTestCase {
    /// #60: tooltips wait 0.6 s, as in the Windows and Linux apps, not AppKit's 1.5 s; one the user set still wins.
    func testTooltipsWaitAsLongAsInTheOtherApps() throws {
        let defaults = UserDefaults.standard
        guard defaults.persistentDomain(forName: UserDefaults.globalDomain)?["NSInitialToolTipDelay"] == nil else {
            throw XCTSkip("NSInitialToolTipDelay is set on this Mac")
        }
        DiffCodeApp.registerDefaults()
        XCTAssertEqual(defaults.integer(forKey: "NSInitialToolTipDelay"), 600)
    }

    /// #207: the first versions of macOS 26 are told not to watch the text for something to fill in, unless the user asks for it.
    func testNothingIsFilledInByItself() throws {
        let key = "NSAutoFillHeuristicControllerEnabled", defaults = UserDefaults.standard
        guard defaults.persistentDomain(forName: UserDefaults.globalDomain)?[key] == nil else { throw XCTSkip("\(key) is set on this Mac") }
        DiffCodeApp.registerDefaults()
        XCTAssertNotNil(defaults.object(forKey: key))
        XCTAssertFalse(defaults.bool(forKey: key))
    }

    /// What is dragged is drawn here, whatever it is: a file with an icon of its own, any other, a folder.
    func testADraggedFileHasAPicture() {
        let pictures = [URL(fileURLWithPath: "/tmp/a.kt"), URL(fileURLWithPath: "/tmp/a.unheard"), URL(fileURLWithPath: "/tmp/src", isDirectory: true)]
            .map { FileIcon.picture(of: $0) }
        for picture in pictures {
            XCTAssertGreaterThan(picture.size.width, 15)
            XCTAssertLessThan(picture.size.height, 40)
        }
        XCTAssertEqual(Set(pictures.compactMap(\.tiffRepresentation)).count, 3)
        // C and Objective-C have the same color, and only their letters tell them apart.
        let letters = ["a.c", "a.m"].map { FileIcon.picture(of: URL(fileURLWithPath: "/tmp/\($0)")).tiffRepresentation }
        XCTAssertNotNil(letters[0])
        XCTAssertNotEqual(letters[0], letters[1])
    }
}
