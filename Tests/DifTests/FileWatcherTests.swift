import XCTest
@testable import DifKit

/// What macOS tells of a folder reaches the app, away from the main thread, and no longer once nobody listens. The watching itself is
/// started and stopped on a queue of its own (#207).
final class FileWatcherTests: XCTestCase {
    private final class Told: @unchecked Sendable {
        private let lock = NSLock()
        private var changes: [FileWatcher.Changes] = []
        private var onMain = false

        func note(_ change: FileWatcher.Changes) {
            lock.withLock {
                changes.append(change)
                onMain = onMain || Thread.isMainThread
            }
        }

        var count: Int { lock.withLock { changes.count } }
        var wasOnMain: Bool { lock.withLock { onMain } }
    }

    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("dif-watch-\(UUID().uuidString)").resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try? FileManager.default.removeItem(at: folder) }

    /// Writes until `told` hears of it.
    private func write(until told: Told, moreThan count: Int) throws {
        for n in 0..<200 where told.count <= count {
            try Data("\(n)".utf8).write(to: folder.appendingPathComponent("a.txt"))
            Thread.sleep(forTimeInterval: 0.05)
        }
        XCTAssertGreaterThan(told.count, count)
    }

    func testChangesAreToldOfUntilItStops() throws {
        let told = Told()
        let watcher = FileWatcher(root: folder) { told.note($0) }
        try write(until: told, moreThan: 0)
        XCTAssertFalse(told.wasOnMain)
        watcher.stop()
        // What was on its way comes in.
        Thread.sleep(forTimeInterval: 0.6)
        let count = told.count
        try Data("more".utf8).write(to: folder.appendingPathComponent("b.txt"))
        Thread.sleep(forTimeInterval: 0.6)
        XCTAssertEqual(told.count, count)
    }

    /// Whoever has a file watched reads it meanwhile, and what was written between the two would never show: the file is told of
    /// once the watching has begun, whether anything happened or not.
    func testAFileIsToldOfOnceTheWatchingHasBegun() throws {
        let file = folder.appendingPathComponent("a.txt"), told = Told()
        try Data("one".utf8).write(to: file)
        // The writing just now is not what is told of below.
        Thread.sleep(forTimeInterval: 0.6)
        let watcher = FileWatcher(root: file, isFile: true) { told.note($0) }
        for _ in 0..<40 where told.count == 0 { Thread.sleep(forTimeInterval: 0.05) }
        XCTAssertGreaterThan(told.count, 0)
        XCTAssertFalse(told.wasOnMain)
        watcher.stop()
    }

    /// One let go of at once, before it had started, and many at a time: nothing is told of, and nothing breaks.
    func testOneLetGoOfTellsNothing() throws {
        let told = Told()
        for _ in 0..<50 { _ = FileWatcher(root: folder) { told.note($0) } }
        Thread.sleep(forTimeInterval: 0.6)
        let count = told.count
        try Data("more".utf8).write(to: folder.appendingPathComponent("b.txt"))
        Thread.sleep(forTimeInterval: 0.6)
        XCTAssertEqual(told.count, count)
    }
}
