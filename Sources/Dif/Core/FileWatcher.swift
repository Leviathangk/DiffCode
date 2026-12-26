import Foundation
import CoreServices

/// Recursive FSEvents watcher for one repository, or for one file.
///
/// FSEvents is kernel-coalesced, so an idle repo costs nothing. Events from inside `.git`
/// are filtered down to the few files that actually signal a state change (HEAD, index, refs),
/// which keeps git's own object churn from triggering refresh storms.
final class FileWatcher {
    /// What happened since the callback was last called.
    struct Changes: Equatable {
        /// Files of the working tree changed.
        var files = false
        /// Git's state changed: HEAD, the index or a ref.
        var gitState = false
    }

    private let stream: Stream

    /// - Parameters:
    ///   - isFile: `root` is a file, by its real path: whatever is told is of it, when it is written, replaced, deleted or back again.
    ///   - callback: called on the watcher's own queue, never the main thread, and never with nothing changed.
    init(root: URL, isFile: Bool = false, callback: @escaping @Sendable (Changes) -> Void) {
        stream = Stream(root: root.path, isFile: isFile, callback: callback)
        stream.start()
    }

    deinit { stream.stop() }

    func stop() { stream.stop() }

    /// What macOS tells of. Starting and stopping ask its file events service and wait for the answer, which is slow to come when
    /// that service is busy (#207): both happen on the queue the events come on, and the window never waits.
    private final class Stream: @unchecked Sendable {
        private let root: String
        private let isFile: Bool
        private let callback: @Sendable (Changes) -> Void
        private let queue = DispatchQueue(label: "dif.filewatcher", qos: .utility)
        /// Used on the queue only.
        private var events: FSEventStreamRef?

        init(root: String, isFile: Bool, callback: @escaping @Sendable (Changes) -> Void) {
            self.root = root
            self.isFile = isFile
            self.callback = callback
        }

        func start() {
            let asked = DispatchTime.now()
            queue.async(qos: .userInitiated) {
                self.begin()
                // What changed before this was not told of. A file has been read by now, and git takes longer than this to start.
                if self.isFile || DispatchTime.now() > asked + 0.01 { self.callback(Changes(files: true, gitState: !self.isFile)) }
            }
        }

        /// Nothing is told of any more once the queue has come to this. Until then it holds on to the stream.
        func stop() {
            queue.async(qos: .userInitiated) {
                guard let events = self.events else { return }
                FSEventStreamStop(events)
                FSEventStreamInvalidate(events)
                FSEventStreamRelease(events)
                self.events = nil
            }
        }

        private func begin() {
            var context = FSEventStreamContext(version: 0, info: Unmanaged.passUnretained(self).toOpaque(),
                                               retain: nil, release: nil, copyDescription: nil)
            let flags = UInt32(kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagUseCFTypes)
            guard let events = FSEventStreamCreate(kCFAllocatorDefault, { _, info, count, paths, flags, _ in
                guard let info else { return }
                let stream = Unmanaged<Stream>.fromOpaque(info).takeUnretainedValue()
                let list = unsafeBitCast(paths, to: NSArray.self) as? [String] ?? []
                let changes = stream.isFile ? Changes(files: true)
                    : FileWatcher.changes(Array(list.prefix(count)), flags: Array(UnsafeBufferPointer(start: flags, count: count)))
                if changes != Changes() { stream.callback(changes) }
            }, &context, [root] as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 0.25, flags) else { return }
            self.events = events
            FSEventStreamSetDispatchQueue(events, queue)
            FSEventStreamStart(events)
        }
    }

    /// Reads what macOS tells of, each path with its flags.
    static func changes(_ paths: [String], flags: [FSEventStreamEventFlags]) -> Changes {
        var changes = Changes()
        for (path, flags) in zip(paths, flags) {
            let inner = path.range(of: "/.git/").map { path[$0.upperBound...] }
            // Too much at once: macOS names the folder only, and anything below it may have changed (#202), git's state
            // too unless the folder is one of git's own with none of it.
            if flags & UInt32(kFSEventStreamEventFlagMustScanSubDirs) != 0 {
                if let inner, !inner.hasPrefix("refs") { continue }
                changes = Changes(files: true, gitState: true)
            } else if let inner {
                if inner.hasSuffix(".lock") { continue }
                let name = (path as NSString).lastPathComponent
                // Not FETCH_HEAD: every fetch rewrites it, one that brought nothing too (#51); a fetch that brought
                // something moved a ref under refs/ or in packed-refs.
                if ["HEAD", "index", "ORIG_HEAD", "MERGE_HEAD", "packed-refs"].contains(name) || inner.hasPrefix("refs/") {
                    changes.gitState = true
                }
            } else if !path.hasSuffix("/.git") {
                changes.files = true
            }
        }
        return changes
    }
}
