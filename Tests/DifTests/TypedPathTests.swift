import XCTest
@testable import DifKit

/// Paths and folders in Find File… The cases are the same as in the Rust crate's tests, but for Windows' own paths.
final class TypedPathTests: XCTestCase {
    private func typed(_ raw: String) -> TypedPath { TypedPath(raw, home: "/home/me") }

    private func check(_ raw: String, _ text: String, _ line: Int?, isWhole: Bool = false, wantsFolder: Bool = false, at: UInt = #line) {
        let path = typed(raw)
        XCTAssertEqual(path.text, text, line: at)
        XCTAssertEqual(path.line, line, line: at)
        XCTAssertEqual(path.isWhole, isWhole, line: at)
        XCTAssertEqual(path.wantsFolder, wantsFolder, line: at)
    }

    func testWhatIsPastedIsReadAsAPath() {
        check("mavm", "mavm", nil)
        check(" src/a.rs:42 ", "src/a.rs", 42)
        check("/work/shop/src/a.rs:42:7", "/work/shop/src/a.rs", 42, isWhole: true)
        check("'./src/My File.txt'", "src/My File.txt", nil)
        check("~/shop/src/", "/home/me/shop/src", nil, isWhole: true, wantsFolder: true)
        check("~", "/home/me", nil, isWhole: true)
        check("/", "/", nil, isWhole: true)
        check("a:0", "a:0", nil)
        check("back\\slash", "back\\slash", nil)
    }

    func testAWholePathIsFoundBelowItsProject() {
        XCTAssertEqual(TypedPath.plain("/work/shop/./src/../docs//a.md"), "/work/shop/docs/a.md")
        XCTAssertEqual(TypedPath.plain("/../.."), "/")
        XCTAssertEqual(TypedPath.below("/work/shop", "/work/shop/src/a.rs"), "src/a.rs")
        XCTAssertEqual(TypedPath.below("/work/shop", "/work/shop"), "")
        XCTAssertEqual(TypedPath.below("/", "/work"), "work")
        XCTAssertNil(TypedPath.below("/work/shop", "/work/shop-two/a.rs"))
        XCTAssertNil(TypedPath.below("/work/shop", "/work"))
    }

    /// What is found, folders with a slash behind them and what git ignores in brackets.
    private func found(_ raw: String, onDisk: TypedPath.Place? = nil) -> [String] {
        let files = ["README.md", "docs/guide.md", "src/pay/Card.kt", "src/pay/ui/Form.kt", "src/payment.kt", "src/Main.kt", "src/old/pay/Coin.kt"]
        let path = typed(raw)
        return TypedPath.find(path.text, wantsFolder: path.wantsFolder, isWhole: path.isWhole, files: files, folders: TypedPath.folders(of: files),
                              ignored: [".env", "build/", "src/pay/out/", "src/local.properties"], onDisk: onDisk).map {
            let path = $0.path + ($0.isFolder ? "/" : "")
            return $0.isIgnored ? "[\(path)]" : path
        }
    }

    func testFoldersAreEveryOneThatHoldsAFile() {
        XCTAssertEqual(TypedPath.folders(of: ["a.txt", "x/y/z/a.txt", "x/y/z/b.txt", "x/c.txt", "w/d.txt"]), ["x/y/z", "x/y", "x", "w"])
    }

    func testAFileStaysFirstAndFoldersComeBehindIt() {
        XCTAssertEqual(found("form"), ["src/pay/ui/Form.kt"])
        // The whole name of two folders: right behind the best file, whose name begins so.
        XCTAssertEqual(Array(found("pay").prefix(3)), ["src/payment.kt", "src/pay/", "src/old/pay/"])
        XCTAssertEqual(Array(found("pa").prefix(3)), ["src/payment.kt", "src/pay/", "src/old/pay/"])
        // No file is named so: the folder is what is meant.
        XCTAssertEqual(found("ui").first, "src/pay/ui/")
        // Only a piece of a folder's name: a file that has it in its path stays what ↩ opens.
        XCTAssertEqual(Array(found("ol").prefix(2)), ["src/old/pay/Coin.kt", "src/old/"])
    }

    func testAPathTypedWholeComesFirst() {
        XCTAssertEqual(found("src/pay").first, "src/pay/")
        XCTAssertEqual(Array(found("pay/").prefix(2)), ["src/pay/", "src/old/pay/"])
        XCTAssertEqual(found("src/pay/Card.kt"), ["src/pay/Card.kt"])
        XCTAssertEqual(found("old/pay").first, "src/old/pay/")
        XCTAssertEqual(found("src/nothing/here"), [])
    }

    func testWhatGitIgnoresIsFoundToo() {
        XCTAssertEqual(found(".env"), ["[.env]"])
        XCTAssertEqual(found("build").first, "[build/]")
        XCTAssertEqual(found("local"), ["[src/local.properties]"])
        XCTAssertEqual(found("src/pay/out").first, "[src/pay/out/]")
        XCTAssertEqual(found("build/app/a.jar", onDisk: .init(path: "build/app/a.jar", isIgnored: true)), ["[build/app/a.jar]"])
        let ignored = ["build/", ".env"]
        for path in ["build", "build/app/a.jar", ".env"] { XCTAssertTrue(TypedPath.isIgnored(path, by: ignored), path) }
        for path in ["builder", "src/.env"] { XCTAssertFalse(TypedPath.isIgnored(path, by: ignored), path) }
    }
}
