import AppKit

/// A table as it is drawn: the text of its cells, and how wide its columns and how tall its rows are.
@MainActor
final class MarkdownTableLayout {
    static let paddingX: CGFloat = 12
    static let paddingY: CGFloat = 7

    struct Picture {
        var url: URL
        /// Its own size, in points.
        var size: NSSize
    }

    struct Cell {
        var text: NSAttributedString
        /// Shown in place of the text: the cell is a picture and nothing else.
        var picture: Picture?
    }

    struct CellIndex: Equatable {
        var row: Int
        var column: Int
    }

    /// The cell being edited in the field over it (#42): its text is the field's to draw, and a ring goes round it.
    let open: CellIndex?

    /// The header first. Every row has as many cells as the header.
    let cells: [[Cell]]
    private(set) var columns: [CGFloat] = []
    private(set) var rows: [CGFloat] = []
    private(set) var size: NSSize = .zero
    private let natural: [CGFloat]
    /// How wide and how tall the text of each cell is with all the room it wants.
    private let whole: [[NSSize]]
    /// How tall the cells that had to wrap came out, and at which width; by row and column.
    private var wrapped: [Int: (width: CGFloat, height: CGFloat)] = [:]
    private var laidOutWidth: CGFloat?
    private let images: MarkdownImages
    /// A header of empty cells takes no room: the table is one of pictures or of plain rows.
    private let emptyHeader: Bool
    private let alignments: [MarkdownDocument.Alignment]
    /// The widest a picture is asked to be before the table is fitted into the page.
    private static let pictureWidth: CGFloat = 420
    private static let drawing: NSString.DrawingOptions = [.usesLineFragmentOrigin, .usesFontLeading]
    /// More room than any page has.
    private static let boundless = NSSize(width: 100_000, height: CGFloat.greatestFiniteMagnitude)

    /// `cells`: the rows as the source has them, the header first; a row with fewer cells than the header gets
    /// empty ones, and cells past the header's are not shown, as on GitHub.
    init(cells source: [[Cell]], alignments: [MarkdownDocument.Alignment], images: MarkdownImages, open: CellIndex? = nil) {
        self.images = images
        self.open = open
        self.alignments = alignments
        let count = max(1, alignments.count)
        var cells: [[Cell]] = []
        for row in source {
            var line: [Cell] = []
            for column in 0..<count {
                let given = column < row.count ? row[column] : Cell(text: NSAttributedString(), picture: nil)
                let text = NSMutableAttributedString(attributedString: given.text)
                text.addAttribute(.paragraphStyle, value: Self.paragraphStyle(column < alignments.count ? alignments[column] : .none),
                                  range: NSRange(location: 0, length: text.length))
                line.append(Cell(text: text, picture: given.picture))
            }
            cells.append(line)
        }
        self.cells = cells
        emptyHeader = cells.first?.allSatisfy { $0.text.length == 0 && $0.picture == nil } ?? false
        var natural = [CGFloat](repeating: 0, count: count), whole: [[NSSize]] = []
        for row in cells {
            var sizes: [NSSize] = []
            for (column, cell) in row.enumerated() {
                var size = NSSize.zero
                if let picture = cell.picture {
                    size.width = min(picture.size.width, Self.pictureWidth)
                } else if cell.text.length > 0 {
                    let rect = cell.text.boundingRect(with: Self.boundless, options: Self.drawing)
                    size = NSSize(width: ceil(rect.width) + 1, height: ceil(rect.height))
                }
                natural[column] = max(natural[column], size.width)
                sizes.append(size)
            }
            whole.append(sizes)
        }
        self.natural = natural.map { max($0, 24) + Self.paddingX * 2 }
        self.whole = whole
    }

    /// The size a picture is drawn at in a column this wide.
    private func fitted(_ picture: Picture, into width: CGFloat) -> NSSize {
        let scale = min(1, width / max(1, picture.size.width))
        return NSSize(width: (picture.size.width * scale).rounded(), height: (picture.size.height * scale).rounded())
    }

    /// Fits the table into `width`: columns keep the width of their longest cell while there is room, and
    /// the widest ones share what is left when there is not.
    func layout(width available: CGFloat) {
        guard available != laidOutWidth else { return }
        laidOutWidth = available
        let count = natural.count
        var widths = natural
        let total = natural.reduce(0, +)
        if total > available {
            // The narrow columns keep their width; the rest share what is left equally.
            let floor = Self.paddingX * 2 + 40
            var left = max(available, floor * CGFloat(count))
            var open = Array(0..<count).sorted { natural[$0] < natural[$1] }
            while let narrowest = open.first {
                let share = (left / CGFloat(open.count)).rounded(.down)
                if natural[narrowest] <= share {
                    widths[narrowest] = natural[narrowest]
                    left -= natural[narrowest]
                    open.removeFirst()
                } else {
                    for column in open { widths[column] = max(floor, share) }
                    break
                }
            }
        }
        columns = widths
        rows = cells.enumerated().map { index, row in
            if index == 0, emptyHeader { return 0 }
            var height: CGFloat = 0
            for (column, cell) in row.enumerated() {
                let inner = widths[column] - Self.paddingX * 2
                if let picture = cell.picture {
                    height = max(height, fitted(picture, into: inner).height)
                } else if cell.text.length > 0 {
                    height = max(height, textHeight(row: index, column: column, width: inner))
                }
            }
            return max(height, 16) + Self.paddingY * 2
        }
        size = NSSize(width: widths.reduce(0, +), height: rows.reduce(0, +))
    }

    /// How tall the text of a cell is in a column with this much room for it. It is measured again only where it has to wrap,
    /// and at another width than the last time: a long table has tens of thousands of cells, and the width of a page changes
    /// with every step of a window being resized.
    private func textHeight(row: Int, column: Int, width: CGFloat) -> CGFloat {
        let size = whole[row][column]
        if width >= size.width { return size.height }
        let key = row * natural.count + column
        if let known = wrapped[key], known.width == width { return known.height }
        let room = NSSize(width: width, height: CGFloat.greatestFiniteMagnitude)
        let height = ceil(cells[row][column].text.boundingRect(with: room, options: Self.drawing).height)
        wrapped[key] = (width, height)
        return height
    }

    /// Draws the table with its top left corner at `origin`, in a flipped view. Of a long table that is the rows in the part
    /// being drawn, and a little more: letters can reach out of their line.
    func draw(at origin: NSPoint, theme: MarkdownTheme) {
        let frame = NSRect(origin: origin, size: size).insetBy(dx: 0.5, dy: 0.5)
        let part = (NSGraphicsContext.current?.cgContext.boundingBoxOfClipPath ?? frame).insetBy(dx: 0, dy: -24)
        func isSeen(_ y: CGFloat, _ height: CGFloat) -> Bool { y + height >= part.minY && y <= part.maxY }
        let outline = NSBezierPath(roundedRect: frame, xRadius: 6, yRadius: 6)
        NSGraphicsContext.saveGraphicsState()
        outline.addClip()
        var y = origin.y
        for (index, height) in rows.enumerated() {
            let rect = NSRect(x: origin.x, y: y, width: size.width, height: height)
            y += height
            guard isSeen(rect.minY, height) else { continue }
            if index == 0, !emptyHeader {
                theme.tableHeader.setFill()
                rect.fill(using: .sourceOver)
            } else if index % 2 == 0 {
                theme.tableStripe.setFill()
                rect.fill(using: .sourceOver)
            }
        }
        theme.hairline.setFill()
        y = origin.y
        for height in rows.dropLast() where height > 0 {
            y += height
            if isSeen(y, 0) { NSRect(x: origin.x, y: y - 0.5, width: size.width, height: 1).fill(using: .sourceOver) }
        }
        var x = origin.x
        for width in columns.dropLast() {
            x += width
            NSRect(x: x - 0.5, y: origin.y, width: 1, height: size.height).fill(using: .sourceOver)
        }
        NSGraphicsContext.restoreGraphicsState()
        theme.border.setStroke()
        outline.lineWidth = 1
        outline.stroke()

        y = origin.y
        for (index, row) in cells.enumerated() {
            defer { y += rows[index] }
            guard rows[index] > 0, isSeen(y, rows[index]) else { continue }
            x = origin.x
            for (column, cell) in row.enumerated() {
                let rect = NSRect(x: x + Self.paddingX, y: y + Self.paddingY, width: columns[column] - Self.paddingX * 2,
                                  height: rows[index] - Self.paddingY * 2)
                if let picture = cell.picture {
                    let size = fitted(picture, into: rect.width)
                    let frame = NSRect(x: rect.minX + ((rect.width - size.width) / 2).rounded(), y: rect.minY, width: size.width, height: size.height)
                    if let image = images.image(at: picture.url) {
                        NSGraphicsContext.saveGraphicsState()
                        NSBezierPath(roundedRect: frame, xRadius: 4, yRadius: 4).addClip()
                        image.draw(in: frame, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true,
                                   hints: [.interpolation: NSImageInterpolation.high.rawValue])
                        NSGraphicsContext.restoreGraphicsState()
                    }
                } else if cell.text.length > 0, open != CellIndex(row: index, column: column) {
                    cell.text.draw(with: rect, options: Self.drawing)
                }
                x += columns[column]
            }
        }
        // The cell being edited.
        if let open, rows.indices.contains(open.row), rows[open.row] > 0 {
            let ring = NSBezierPath(roundedRect: cellRect(open).offsetBy(dx: origin.x, dy: origin.y).insetBy(dx: 1, dy: 1), xRadius: 3, yRadius: 3)
            ring.lineWidth = 2
            theme.accent.setStroke()
            ring.stroke()
        }
    }

    /// How the text of a column is set: wrapped at words, aligned as its delimiter cell says.
    static func paragraphStyle(_ alignment: MarkdownDocument.Alignment) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineBreakMode = .byWordWrapping
        switch alignment {
        case .center: style.alignment = .center
        case .right: style.alignment = .right
        case .left, .none: style.alignment = .left
        }
        return style
    }

    func paragraphStyle(column: Int) -> NSParagraphStyle {
        Self.paragraphStyle(column < alignments.count ? alignments[column] : .none)
    }

    /// The rectangle of a cell, counted from the table's top left corner.
    func cellRect(_ cell: CellIndex) -> NSRect {
        guard rows.indices.contains(cell.row), columns.indices.contains(cell.column) else { return .zero }
        let x = columns.prefix(cell.column).reduce(0, +), y = rows.prefix(cell.row).reduce(0, +)
        return NSRect(x: x, y: y, width: columns[cell.column], height: rows[cell.row])
    }

    /// Where a cell's text is drawn, counted from the table's top left corner.
    func textRect(_ cell: CellIndex) -> NSRect {
        let rect = cellRect(cell)
        return NSRect(x: rect.minX + Self.paddingX, y: rect.minY + Self.paddingY, width: max(1, rect.width - Self.paddingX * 2),
                      height: max(1, rect.height - Self.paddingY * 2))
    }

    /// The place in a cell's text, as it is drawn, nearest to a point counted from the table's top left corner.
    func characterIndex(_ cell: CellIndex, at point: NSPoint) -> Int {
        guard cells.indices.contains(cell.row), cells[cell.row].indices.contains(cell.column) else { return 0 }
        let text = cells[cell.row][cell.column].text
        guard text.length > 0 else { return 0 }
        let rect = textRect(cell)
        let storage = NSTextStorage(attributedString: text)
        let manager = NSLayoutManager()
        let container = NSTextContainer(size: NSSize(width: rect.width, height: .greatestFiniteMagnitude))
        container.lineFragmentPadding = 0
        manager.addTextContainer(container)
        storage.addLayoutManager(manager)
        var fraction: CGFloat = 0
        let index = manager.characterIndex(for: NSPoint(x: point.x - rect.minX, y: point.y - rect.minY), in: container,
                                           fractionOfDistanceBetweenInsertionPoints: &fraction)
        return min(text.length, fraction > 0.5 ? index + 1 : index)
    }

    /// The cell at a point counted from the table's top left corner.
    func cell(at point: NSPoint) -> (row: Int, column: Int)? {
        guard point.x >= 0, point.y >= 0, point.x < size.width, point.y < size.height else { return nil }
        var row = 0, y: CGFloat = 0
        while row < rows.count - 1, point.y >= y + rows[row] { y += rows[row]; row += 1 }
        var column = 0, x: CGFloat = 0
        while column < columns.count - 1, point.x >= x + columns[column] { x += columns[column]; column += 1 }
        return (row, column)
    }
}
