import Foundation

/// How the lines of a file end. A diff compares the text of the lines, so CRLF for LF shows on none of them: the titles
/// over the two sides name both where that is what changed (`DiffDocument.titles`).
enum LineBreak {
    case lf, crlf
    /// Some one way, some the other.
    case mixed

    /// Nil when there is no line break in `data`. Not for UTF-16.
    init?(_ data: Data) {
        var found: LineBreak?
        LineEndings.forEachBreak(in: data) { bytes, place in
            let this: LineBreak = place > 0 && bytes[place - 1] == 0x0D ? .crlf : .lf
            found = found == nil || found == this ? this : .mixed
            return found != .mixed
        }
        guard let found else { return nil }
        self = found
    }

    var name: String {
        switch self {
        case .lf: return "LF"
        case .crlf: return "CRLF"
        case .mixed: return L("mixed LF and CRLF", "LF、CRLF 混用")
        }
    }
}

enum LineEndings {
    /// `data` with every line ending in `\n` alone, where `TextCodec.splitLines` would see the same lines.
    static func plain(_ data: Data) -> Data {
        guard data.last == 0x0D || LineBreak(data).map({ $0 != .lf }) == true else { return data }
        let plain = ending(data, with: [0x0A])
        return plain.last == 0x0D ? plain.dropLast() : plain
    }

    /// `old` with its lines ending as those of `new` do, for lines of `old` that go into `new`: a file that ends all of
    /// its lines one way keeps doing so. `old` as it is when either has lines that end both ways, or none.
    static func matching(_ old: Data, to new: Data) -> Data {
        switch (LineBreak(old), LineBreak(new)) {
        case (.lf, .crlf): return ending(old, with: [0x0D, 0x0A])
        case (.crlf, .lf): return ending(old, with: [0x0A])
        default: return old
        }
    }

    private static func ending(_ data: Data, with lineBreak: [UInt8]) -> Data {
        var result: [UInt8] = []
        result.reserveCapacity(data.count + data.count / 16)
        var start = 0
        forEachBreak(in: data) { bytes, place in
            let end = place > start && bytes[place - 1] == 0x0D ? place - 1 : place
            result.append(contentsOf: bytes[start..<end])
            result.append(contentsOf: lineBreak)
            start = place + 1
            return true
        }
        result.append(contentsOf: data.dropFirst(start))
        return Data(result)
    }

    /// Calls `body` with the bytes and the place of each `\n` in them, until it returns false.
    fileprivate static func forEachBreak(in data: Data, _ body: (UnsafeRawBufferPointer, Int) -> Bool) {
        data.withUnsafeBytes { bytes in
            guard let base = bytes.baseAddress else { return }
            var at = 0
            while at < bytes.count, let hit = memchr(base + at, 0x0A, bytes.count - at) {
                let place = UnsafeRawPointer(hit) - base
                guard body(bytes, place) else { return }
                at = place + 1
            }
        }
    }
}
