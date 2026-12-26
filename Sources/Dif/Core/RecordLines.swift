import CZstd
import Foundation

/// The lines of a file of records, read a piece at a time: one of Codex's sessions (#206) may be a gigabyte. A file whose name
/// ends in `.zst` is unpacked on the way.
enum RecordLines {
    /// Calls `body` with each line, without its end, until it answers false. The bytes are there for that call only.
    /// - Parameters:
    ///   - piece: how much is read at once: little where the first line will do.
    ///   - stopped: asked between the pieces.
    /// - Returns: false when the file could not be read to its end: it is gone, or damaged.
    @discardableResult
    static func forEach(in file: URL, piece: Int = 1 << 20, stopped: () -> Bool = { false },
                        _ body: (UnsafeRawBufferPointer) -> Bool) -> Bool {
        let descriptor = open(file.path, O_RDONLY | O_CLOEXEC)
        guard descriptor >= 0 else { return false }
        defer { close(descriptor) }
        var lines = Splitter()
        let ended = file.pathExtension == "zst"
            ? unpack(descriptor, piece: min(piece, 1 << 17), stopped: stopped) { lines.take($0, body) }
            : read(descriptor, piece: piece, stopped: stopped) { lines.take($0, body) }
        switch ended {
        case .whole: return lines.finish(body)
        case .enough: return true
        case .broken: return false
        }
    }

    private enum End { case whole, enough, broken }

    private static func read(_ descriptor: Int32, piece: Int, stopped: () -> Bool, _ take: (UnsafeRawBufferPointer) -> Bool) -> End {
        let buffer = UnsafeMutableRawBufferPointer.allocate(byteCount: piece, alignment: 16)
        defer { buffer.deallocate() }
        while !stopped() {
            guard let count = fill(buffer, from: descriptor) else { return .broken }
            if count == 0 { return .whole }
            guard take(UnsafeRawBufferPointer(rebasing: buffer[..<count])) else { return .enough }
        }
        return .enough
    }

    private static func unpack(_ descriptor: Int32, piece: Int, stopped: () -> Bool, _ take: (UnsafeRawBufferPointer) -> Bool) -> End {
        guard let context = ZSTD_createDCtx() else { return .broken }
        defer { ZSTD_freeDCtx(context) }
        let packed = UnsafeMutableRawBufferPointer.allocate(byteCount: piece, alignment: 16)
        // Room for the largest block, 128 KB: with less it would be handed out in bits.
        let plain = UnsafeMutableRawBufferPointer.allocate(byteCount: max(piece, 1 << 17), alignment: 16)
        defer { packed.deallocate(); plain.deallocate() }
        var isWhole = true
        while !stopped() {
            guard let count = fill(packed, from: descriptor) else { return .broken }
            // Cut short in the middle of a frame.
            if count == 0 { return isWhole ? .whole : .broken }
            var input = ZSTD_inBuffer(src: packed.baseAddress, size: count, pos: 0), isFull = false
            // A full piece of plain text may have more behind it, though everything packed was taken in.
            while input.pos < input.size || isFull {
                var output = ZSTD_outBuffer(dst: plain.baseAddress, size: plain.count, pos: 0)
                let left = ZSTD_decompressStream(context, &output, &input)
                guard ZSTD_isError(left) == 0 else { return .broken }
                // Asked again after a frame's end, it would wait for another one.
                (isWhole, isFull) = (left == 0, left != 0 && output.pos == output.size)
                guard take(UnsafeRawBufferPointer(rebasing: plain[..<output.pos])) else { return .enough }
            }
        }
        return .enough
    }

    /// How many bytes were read; 0 at the end of the file, nil when it cannot be read.
    private static func fill(_ buffer: UnsafeMutableRawBufferPointer, from descriptor: Int32) -> Int? {
        while true {
            let count = Darwin.read(descriptor, buffer.baseAddress, buffer.count)
            if count >= 0 { return count }
            if errno != EINTR { return nil }
        }
    }

    /// Puts lines together that begin in one piece and end in another.
    private struct Splitter {
        private var begun: [UInt8] = []

        mutating func take(_ piece: UnsafeRawBufferPointer, _ body: (UnsafeRawBufferPointer) -> Bool) -> Bool {
            guard let base = piece.baseAddress else { return true }
            var start = 0
            while start < piece.count, let found = memchr(base + start, 0x0A, piece.count - start) {
                let end = base.distance(to: UnsafeRawPointer(found))
                let line = UnsafeRawBufferPointer(rebasing: piece[start..<end])
                start = end + 1
                if begun.isEmpty {
                    guard body(line) else { return false }
                } else {
                    begun.append(contentsOf: line)
                    let goesOn = begun.withUnsafeBytes(body)
                    begun.removeAll(keepingCapacity: true)
                    guard goesOn else { return false }
                }
            }
            begun.append(contentsOf: piece[start...])
            return true
        }

        /// The last line, when nothing ends it.
        func finish(_ body: (UnsafeRawBufferPointer) -> Bool) -> Bool {
            if !begun.isEmpty { _ = begun.withUnsafeBytes(body) }
            return true
        }
    }
}

extension UnsafeRawBufferPointer {
    /// Where `text` first is, from `start` on.
    func range(of text: [UInt8], from start: Int = 0) -> Range<Int>? {
        guard let base = baseAddress, !text.isEmpty, start >= 0, count - start >= text.count,
              let found = memmem(base + start, count - start, text, text.count) else { return nil }
        let at = base.distance(to: UnsafeRawPointer(found))
        return at..<(at + text.count)
    }
}
