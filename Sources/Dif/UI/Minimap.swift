import AppKit

/// The minimap (#126): the file in miniature between the code and the overview ruler, off unless asked for in Settings.
/// Side by side it shows the new version. Every row of the pane takes two points, every character one, so the shape of
/// the code, its colours and its changes can be told; a file longer than that scrolls along with the code.
///
/// What is here knows nothing of the canvas: where things go for a scroll position, and the rows painted into pixels.
/// `CodeCanvasView` shows those as one layer, made again only when something in it changed.
enum Minimap {
    static let width: CGFloat = 80
    /// A canvas narrower than this keeps its room for the code.
    static let leastCanvas: CGFloat = 560
    /// How far the marks of changes reach into it from its left edge.
    static let mark: CGFloat = 2

    /// Where things are in the minimap, for one scroll position.
    struct Place: Equatable {
        /// Device pixels a row takes.
        var pitch: Int
        /// Device pixels of the miniature above what is shown.
        var start = 0
        /// The block over the rows in view, in points; nil when the whole file is in view.
        var slider: (top: CGFloat, height: CGFloat)?
        /// How far the block moves from the start of the file to its end.
        var travel: CGFloat = 0

        static func == (a: Place, b: Place) -> Bool {
            a.pitch == b.pitch && a.start == b.start && a.travel == b.travel
                && a.slider?.top == b.slider?.top && a.slider?.height == b.slider?.height
        }
    }

    /// `units`: the pane's height in line heights, the room below its last line included; `top`: how far it is scrolled.
    static func place(units: CGFloat, lineHeight: CGFloat, height: CGFloat, top: CGFloat, scale: CGFloat) -> Place {
        let pitch = max(2, Int(scale * 2))
        let row = CGFloat(pitch) / scale
        let furthest = units * lineHeight - height
        guard furthest > 0.5 else { return Place(pitch: pitch) }
        let block = min(height, height / lineHeight * row)
        let travel = max(0, min(height, units * row) - block)
        let above = max(0, top) / lineHeight * row
        // Longer than the canvas: the block goes from top to bottom once over the file, and the miniature slides under it
        // so that it always covers the rows in view.
        let shown = units * row > height ? min(1, max(0, top / furthest)) * travel : min(above, travel)
        return Place(pitch: pitch, start: Int((max(0, above - shown) * scale).rounded()), slider: (shown, block), travel: travel)
    }

    /// What one row of the miniature shows.
    struct Row: Equatable {
        var text = ""
        var spans: [SyntaxSpan] = []
        /// The part of the text on this row (UTF-16), and the column it starts at (a wrapped line's rows after the first).
        var span = 0..<Int.max
        var indent = 0
        var change: Hunk.Kind?
        /// The line before it was deleted: a thin line above the row.
        var cut = false
        /// The bar of folded code.
        var fold = false
    }

    /// What a picture is made of: one made of the same is the same picture.
    struct Content: Equatable {
        var rows: [Row]
        var place: Place
        var width: Int
        var height: Int
        var scale: CGFloat
        var colors: Colors

        static func == (a: Content, b: Content) -> Bool {
            a.width == b.width && a.height == b.height && a.scale == b.scale && a.colors == b.colors
                && a.place.pitch == b.place.pitch && a.place.start % a.place.pitch == b.place.start % b.place.pitch && a.rows == b.rows
        }
    }

    /// The scheme's colours as the pixels take them.
    struct Colors: Equatable {
        typealias Ink = SIMD4<Float>
        var background: Ink
        var text: Ink
        var fold: Ink
        var syntax: [Ink]
        var modified: Ink, added: Ink, deleted: Ink

        init(_ theme: CanvasTheme) {
            func ink(_ color: CGColor) -> Ink {
                let space = CGColorSpace(name: CGColorSpace.sRGB)!
                guard let c = color.converted(to: space, intent: .defaultIntent, options: nil)?.components, c.count >= 3 else { return Ink(0, 0, 0, 1) }
                return Ink(Float(c[0]), Float(c[1]), Float(c[2]), c.count > 3 ? Float(c[3]) : 1)
            }
            background = ink(theme.background)
            text = ink(theme.text)
            fold = ink(theme.gutterText)
            syntax = theme.syntax.map(ink)
            modified = ink(theme.modifiedMark)
            added = ink(theme.addedMark)
            deleted = ink(theme.deletedMark)
        }

        func mark(_ kind: Hunk.Kind) -> Ink {
            switch kind {
            case .modified: modified
            case .added: added
            case .deleted: deleted
            }
        }
    }

    private static func over(_ ink: Colors.Ink, _ weight: Float, _ under: Colors.Ink) -> Colors.Ink {
        let a = ink.w * weight
        var mixed = ink * a + under * (1 - a)
        mixed.w = 1
        return mixed
    }

    /// 0xFFRRGGBB.
    private static func pixel(_ c: Colors.Ink) -> UInt32 {
        func byte(_ v: Float) -> UInt32 { UInt32((min(1, max(0, v)) * 255).rounded()) }
        return 0xFF00_0000 | byte(c.x) << 16 | byte(c.y) << 8 | byte(c.z)
    }

    static func pixels(_ content: Content) -> [UInt32] {
        let w = content.width, h = content.height, pitch = content.place.pitch, colors = content.colors
        let background = colors.background
        let cell = max(1, Int(content.scale))
        let mark = max(1, Int((Self.mark * content.scale).rounded()))
        let left = mark + cell * 2
        let cells = inkCells(pitch: pitch, cell: cell)
        let skipped = content.place.start % pitch
        var out = [UInt32](repeating: pixel(background), count: w * h)
        out.withUnsafeMutableBufferPointer { out in
            func fill(_ x: Range<Int>, _ y: Range<Int>, _ color: UInt32) {
                for y in max(0, y.lowerBound)..<max(0, min(h, y.upperBound)) where y < h {
                    for x in x.clamped(to: 0..<w) { out[y * w + x] = color }
                }
            }
            for (index, row) in content.rows.enumerated() {
                let top = index * pitch - skipped
                guard top < h else { break }
                var under = background
                if let kind = row.change {
                    under = over(colors.mark(kind), 0.2, background)
                    fill(0..<w, top..<top + pitch, pixel(under))
                    fill(0..<mark, top..<top + pitch, pixel(over(colors.mark(kind), 1, background)))
                } else if row.cut {
                    fill(0..<w, top..<top + max(1, pitch / 2), pixel(over(colors.deleted, 1, background)))
                }
                if row.fold {
                    fill(left..<w, top..<top + 1, pixel(over(colors.fold, 0.5, background)))
                    continue
                }
                var token = 0, column = row.indent, at = -1, next = 0
                for scalar in row.text.unicodeScalars {
                    at = next
                    next += scalar.value > 0xFFFF ? 2 : 1
                    if at < row.span.lowerBound { continue }
                    let x = left + column * cell
                    if at >= row.span.upperBound || x >= w { break }
                    if scalar == "\t" {
                        column = (column / 4 + 1) * 4
                        continue
                    }
                    if scalar == " " {
                        column += 1
                        continue
                    }
                    let wide = scalar.value >= 0x2E80 ? 2 : 1
                    while token < row.spans.count, Int(row.spans[token].start + row.spans[token].length) <= at { token += 1 }
                    var color = colors.text
                    if token < row.spans.count, Int(row.spans[token].start) <= at {
                        color = colors.syntax[Int(row.spans[token].kind.rawValue)]
                    }
                    let weights = cells[kind(of: scalar)]
                    for dy in 0..<pitch where top + dy >= 0 && top + dy < h {
                        for dx in 0..<cell * wide where x + dx < w {
                            let weight = weights[dy * cell + dx % cell]
                            if weight > 0 { out[(top + dy) * w + x + dx] = pixel(over(color, weight, under)) }
                        }
                    }
                    column += wide
                }
            }
        }
        return out
    }

    static func image(_ content: Content) -> CGImage? {
        let data = pixels(content).withUnsafeBufferPointer { Data(buffer: $0) }
        guard let provider = CGDataProvider(data: data as CFData), let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        return CGImage(width: content.width, height: content.height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: content.width * 4,
                       space: space, bitmapInfo: info, provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }

    // MARK: Ink

    /// How much ink each kind of character leaves in its little cell, so that a row of them looks like a row of text
    /// rather than a bar: a cell is a few pixels, filled by where the character has its strokes. Top, middle, bottom: how
    /// dark it is there; a quarter of the row below them stays clear.
    private static let kinds: [(top: Float, middle: Float, bottom: Float)] = [
        // a, c, e …; capitals, digits, b, d …; g, p, q, y; full stops and commas.
        (0.3, 0.8, 0.8), (0.8, 0.8, 0.8), (0.3, 0.85, 0.9), (0, 0, 0.6),
        // Quotes; dashes and signs; brackets; CJK.
        (0.6, 0.1, 0), (0.1, 0.7, 0.1), (0.55, 0.55, 0.55), (0.85, 0.85, 0.85),
    ]

    private static func inkCells(pitch: Int, cell: Int) -> [[Float]] {
        kinds.map { kind in
            let bands = [kind.top, kind.middle, kind.bottom, 0]
            return (0..<pitch).flatMap { y -> [Float] in
                // The mean of the bands this pixel covers.
                let from = Float(y) * 4 / Float(pitch), to = Float(y + 1) * 4 / Float(pitch)
                let sum = bands.indices.reduce(Float(0)) { $0 + bands[$1] * max(0, min(Float($1 + 1), to) - max(Float($1), from)) }
                let weight = sum / (to - from)
                // The last column of a character is lighter: the gap before the next.
                return (0..<cell).map { cell > 1 && $0 + 1 == cell ? weight * 0.6 : weight }
            }
        }
    }

    private static func kind(of scalar: Unicode.Scalar) -> Int {
        switch scalar {
        case "a", "c", "e", "m", "n", "o", "r", "s", "u", "v", "w", "x", "z": 0
        case "g", "p", "q", "y": 2
        case ".", ",", "_", "…": 3
        case "'", "\"", "`", "^", "*": 4
        case "-", "=", "~", "+", "<", ">", ":", ";": 5
        case "(", ")", "[", "]", "{", "}", "|", "/", "\\", "!", "?": 6
        default: scalar.value >= 0x2E80 ? 7 : 1
        }
    }
}
