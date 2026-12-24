import AppKit
import ImageIO
import XCTest
@testable import DifKit

/// Icons the user gives projects in DiffCode (#183): shown in place of the recognised one, kept across launches, never
/// written into the project, gone with it.
final class OwnIconTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("own-icons-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder.appendingPathComponent("shop"), withIntermediateDirectories: true)
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    private enum Colour: Equatable { case red, green, blue, other }

    /// A PNG of one colour.
    @discardableResult
    private func picture(_ path: String, _ colour: Colour, width: Int = 128, height: Int = 128) throws -> URL {
        let file = folder.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let one = { (which: Colour) -> CGFloat in which == colour ? 1 : 0 }
        context.setFillColor(CGColor(srgbRed: one(.red), green: one(.green), blue: one(.blue), alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(file as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()), nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return file
    }

    /// The colour in the middle of an icon.
    @MainActor private func colour(_ icon: NSImage?) -> Colour? {
        guard let image = icon?.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let middle = NSBitmapImageRep(cgImage: image).colorAt(x: image.width / 2, y: image.height / 2)?.usingColorSpace(.sRGB) else { return nil }
        switch (middle.redComponent > 0.6, middle.greenComponent > 0.6, middle.blueComponent > 0.6) {
        case (true, false, false): return .red
        case (false, true, false): return .green
        case (false, false, true): return .blue
        default: return .other
        }
    }

    @MainActor private func waitUntil(_ what: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        for _ in 0..<500 {
            if condition() { return }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTFail("still waiting for \(what)", line: line)
    }

    @MainActor private func store() -> AppStore { AppStore(single: SingleRepository(folder: folder, roots: [], inRepository: false)) }

    @MainActor func testAPickedPictureStandsForTheProjectUntilTheDefaultIsRestored() async throws {
        let recognised = try picture("shop/.idea/icon.png", .red), mine = try picture("mine.png", .blue)
        let store = store(), shop = Project(url: folder.appendingPathComponent("shop"))
        store.projects = [shop]
        addTeardownBlock { [file = shop.ownIconFile] in try? FileManager.default.removeItem(at: file) }
        shop.lookForIcon()
        try await waitUntil("the recognised one") { self.colour(shop.icon) == .red }
        XCTAssertFalse(shop.hasOwnIcon)

        store.setIcon(from: mine, of: shop)
        try await waitUntil("the picked one") { self.colour(shop.icon) == .blue }
        XCTAssertTrue(shop.hasOwnIcon)
        XCTAssertEqual(try FileManager.default.subpathsOfDirectory(atPath: shop.url.path).sorted(), [".idea", ".idea/icon.png"],
                       "nothing is written into the project")

        // The picture it was made from may go, and the next launch has it.
        try FileManager.default.removeItem(at: mine)
        let again = Project(url: shop.url)
        again.lookForIcon()
        try await waitUntil("the next launch") { self.colour(again.icon) == .blue }

        store.restoreIcon(of: shop)
        try await waitUntil("the default") { self.colour(shop.icon) == .red }
        XCTAssertFalse(shop.hasOwnIcon)
        XCTAssertFalse(FileManager.default.fileExists(atPath: shop.ownIconFile.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: recognised.path))
    }

    @MainActor func testAFileThatIsNoPictureIsRefusedAndTheIconStays() async throws {
        let mine = try picture("mine.png", .blue), notes = folder.appendingPathComponent("notes.png")
        try Data("just some notes".utf8).write(to: notes)
        let store = store(), shop = Project(url: folder.appendingPathComponent("shop"))
        store.projects = [shop]
        addTeardownBlock { [file = shop.ownIconFile] in try? FileManager.default.removeItem(at: file) }
        store.setIcon(from: mine, of: shop)
        try await waitUntil("the picked one") { self.colour(shop.icon) == .blue }

        store.setIcon(from: notes, of: shop)
        try await waitUntil("the refusal") { store.dialog != nil }
        XCTAssertTrue(try XCTUnwrap(store.dialog).message.contains("notes.png"))
        store.dialog = nil
        store.setIcon(from: folder.appendingPathComponent("gone.png"), of: shop)
        try await waitUntil("a file that is gone") { store.dialog != nil }
        shop.lookForIcon(again: true)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(colour(shop.icon), .blue)
    }

    /// Several work trees of one repository all have its app's icon: that is why each can be given its own.
    @MainActor func testAWorkTreeShowsOnlyAnIconTheUserGaveIt() async throws {
        try picture("shop/.idea/icon.png", .red)
        try picture("next/.idea/icon.png", .red)
        let store = store(), shop = Project(url: folder.appendingPathComponent("shop")), next = Project(url: folder.appendingPathComponent("next"))
        next.worktreeOf = shop.id
        store.projects = [shop, next]
        addTeardownBlock { [file = next.ownIconFile] in try? FileManager.default.removeItem(at: file) }
        shop.lookForIcon()
        next.lookForIcon()
        try await waitUntil("the repository's") { self.colour(shop.icon) == .red }
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertNil(next.icon)
        XCTAssertTrue(next.showsWorktreeMark, "a quiet mark, as before")

        store.setIcon(from: try picture("green.png", .green), of: next)
        try await waitUntil("its own") { self.colour(next.icon) == .green }
        XCTAssertFalse(next.showsWorktreeMark)
        XCTAssertNotEqual(shop.ownIconFile, next.ownIconFile)
        store.restoreIcon(of: next)
        try await waitUntil("the quiet mark") { next.showsWorktreeMark && next.icon == nil }
    }

    /// One on another computer has nothing recognised in it, but can be given an icon from here.
    @MainActor func testAProjectOnAnotherComputerCanHaveOne() async throws {
        let server = Project(url: try XCTUnwrap(URL(string: "ssh://me@example.com/srv/app-\(UUID().uuidString)")))
        XCTAssertTrue(server.isRemote)
        addTeardownBlock { [file = server.ownIconFile] in try? FileManager.default.removeItem(at: file) }
        store().setIcon(from: try picture("server.png", .green), of: server)
        try await waitUntil("its icon") { self.colour(server.icon) == .green }
    }

    @MainActor func testALargePictureIsKeptSmallAndKeepsItsShape() async throws {
        let wide = try picture("wide.png", .blue, width: 2000, height: 500), kept = folder.appendingPathComponent("icons/kept.png")
        try OwnIcon.keep(wide, as: kept)
        let image = try XCTUnwrap(OwnIcon.read(kept, pixels: 4000))
        XCTAssertEqual([image.width, image.height], [256, 64])

        let drop = folder.appendingPathComponent("drop.svg")
        try Data(#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="blue"/></svg>"#.utf8).write(to: drop)
        try OwnIcon.keep(drop, as: kept)
        XCTAssertEqual(OwnIcon.read(kept, pixels: 96)?.width, 96, "a drawing is kept as a picture")

        let shop = Project(url: folder.appendingPathComponent("shop"))
        addTeardownBlock { [file = shop.ownIconFile] in try? FileManager.default.removeItem(at: file) }
        store().setIcon(from: wide, of: shop)
        try await waitUntil("its icon") { shop.icon != nil }
        XCTAssertEqual(shop.icon?.size, NSSize(width: 24, height: 6))
    }

    /// Taken out of the list, its icon goes too, unless a window of one folder's repositories did it; a closed tab's Undo
    /// brings it back.
    @MainActor func testARemovedProjectLeavesNoIconAndTheUndoBringsItBack() async throws {
        let defaults = UserDefaults.standard
        let listKeys = ["projects", "selectedProject", "projectGroups", "collapsedProjects", "setAsideProjects", "setAsideFolded"]
        let saved = listKeys.map { defaults.object(forKey: $0) }
        addTeardownBlock { for (key, value) in zip(listKeys, saved) { defaults.set(value, forKey: key) } }
        let main = AppStore(), shop = Project(url: folder.appendingPathComponent("shop"))
        main.projects = [shop]
        let file = shop.ownIconFile
        addTeardownBlock { try? FileManager.default.removeItem(at: file) }
        main.setIcon(from: try picture("mine.png", .blue), of: shop)
        try await waitUntil("its icon") { shop.hasOwnIcon }
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))

        let window = store(), there = Project(url: shop.url)
        window.projects = [there]
        window.remove(there)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))

        main.closeTab(shop.key)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        main.toastAction?.handler()
        defer { main.projects.forEach { $0.stopWatching() } }
        let back = try XCTUnwrap(main.projects.first)
        back.lookForIcon()
        try await waitUntil("its icon again") { self.colour(back.icon) == .blue }
        main.remove(back)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }
}
