import AppKit
import CryptoKit
import ImageIO

extension NSAttributedString.Key {
    /// On characters that take no room: markers the caret is not in.
    static let markdownHidden = NSAttributedString.Key("DifMarkdownHidden")
    /// On a character that stands for something drawn in its place (a `MarkdownBox`).
    static let markdownBox = NSAttributedString.Key("DifMarkdownBox")
    /// On text with a rounded background behind it: code in a line, a key.
    static let markdownChip = NSAttributedString.Key("DifMarkdownChip")
    /// Where a link leads (a String).
    static let markdownLink = NSAttributedString.Key("DifMarkdownLink")
    /// On a line break that is laid out as a space, so that the next source line flows on.
    static let markdownJoin = NSAttributedString.Key("DifMarkdownJoin")
}

extension NSRange {
    init(_ range: Range<Int>) { self.init(location: range.lowerBound, length: range.count) }
}

/// Something drawn in the place of one character.
final class MarkdownBox: NSObject {
    enum Content: Equatable {
        /// Nothing: gives a line whose text is all hidden a place in the layout.
        case anchor
        case image(URL)
        /// A picture that is not shown (it is on the network, or missing): what it is called.
        case placeholder(String)
        /// A badge whose address says what it shows, so it is drawn without asking the network.
        case badge(label: String, message: String, color: UInt32)
        /// An index into the document's tables.
        case table(Int)
        /// A formula (#42): its TeX, `display` set on its own line, a `block` of its own as wide as the column.
        case formula(String, display: Bool, block: Bool)
        /// A Mermaid diagram (#42): its source.
        case diagram(String)
    }

    let content: Content
    let size: NSSize
    /// What a formula or a diagram draws, set.
    let figure: MarkdownFigure?

    init(_ content: Content, size: NSSize = .zero, figure: MarkdownFigure? = nil) {
        self.content = content
        self.size = size
        self.figure = figure
    }

    /// How far below the baseline it reaches: a small one sits in the line as a word does, a picture stands on it,
    /// a formula in a line sits on the baseline as its text does.
    var descent: CGFloat {
        switch content {
        case .badge, .placeholder: return 5
        case .formula, .diagram: return figure?.descent ?? 0
        case .anchor, .image, .table: return 0
        }
    }

    /// A formula or a diagram drawn in place of a block of source.
    var isBlockFigure: Bool {
        switch content {
        case .formula(_, _, let block): return block
        case .diagram: return true
        default: return false
        }
    }

    override func isEqual(_ object: Any?) -> Bool {
        guard let other = object as? MarkdownBox else { return false }
        return other.content == content && other.size == size
    }

    override var hash: Int { Int(size.width) &* 31 &+ Int(size.height) }
}

/// How one source line is laid out and what is drawn around its text.
struct MarkdownLineLook: Equatable {
    enum Marker: Equatable {
        /// A bullet, by how deep its list is.
        case bullet(Int)
        case number(String)
        case task(checked: Bool)
    }

    /// Lines next to each other with the same panel share one background.
    enum Panel: Equatable { case code(Int), table(Int), html(Int) }

    /// The height of each of its line fragments, and where the baseline is in it.
    var height: CGFloat
    var baseline: CGFloat
    /// Room above its first fragment and below its last, inside the line's own background.
    var spaceBefore: CGFloat = 0
    var spaceAfter: CGFloat = 0
    /// Room above all of that, outside the background: the line starts something new right under something else.
    var gapBefore: CGFloat = 0
    /// How many of its quote bars carry on from the line above, through that room.
    var quoteBarsAbove = 0
    /// Where its text starts.
    var indent: CGFloat = 0
    /// The left edges of the quote bars it stands behind.
    var quoteBars: [CGFloat] = []
    var marker: Marker?
    /// The left edge of the marker's column.
    var markerX: CGFloat = 0
    var panel: Panel?
    /// The left edge of the panel.
    var panelX: CGFloat = 0
    /// A hairline under the line (the two largest headings).
    var underline = false
    /// A rule across the line, in the place of its text.
    var rule = false
    /// The fragment's height is the font's own (a line of text whose markers hide something taller).
    var collapsed = false
    /// What the block of source this line closes makes, drawn under it while it is typed in (#42): its formula or
    /// its diagram. Its room is part of `spaceAfter`, outside the block's panel.
    var preview: MarkdownBox?

    /// The room above a preview and below it.
    static let previewGap: CGFloat = 10

    /// What a preview adds to the line's height.
    var previewRoom: CGFloat { preview.map { $0.size.height + 2 * Self.previewGap } ?? 0 }
}

/// What of the source is shown as written: the things the selection lies inside.
struct MarkdownReveal: Equatable {
    /// The table cell being edited in the field over it (#42): its table, row and column, and the part of the source
    /// the field holds. The table draws that cell from its source, markers and all, so that the field's text fits.
    struct Cell: Equatable {
        var table: Int
        var row: Int
        var column: Int
        var text: Range<Int>
    }

    var selection: Range<Int>?
    /// Everything inside it shows as written: the text of the cell being edited.
    var whole: Range<Int>?
    var cell: Cell?

    func shows(_ range: Range<Int>) -> Bool {
        if let whole, whole.lowerBound <= range.lowerBound, range.upperBound <= whole.upperBound { return true }
        guard let selection else { return false }
        return range.lowerBound <= selection.lowerBound && selection.upperBound <= range.upperBound
    }
}

/// The pictures of a document: where a reference leads, how large the picture is, and the picture itself.
@MainActor
final class MarkdownImages {
    /// The folder of the document, and of the repository (a path that starts with `/` counts from there).
    var base: URL?
    var root: URL?
    /// Where pictures are read from when the document is a commit's version: the same commit, with git, in the
    /// background (so a picture shows as it was then, and a repository on another computer has them too).
    var revision: Revision?
    /// Whether pictures on the web are fetched. A setting, off by default: fetching one tells its server that the
    /// file was opened.
    var fetchesWeb = false
    /// The data of pictures written into their references, where the page holds only a name for it (`MarkdownExcerpt`).
    var data: [String: String] = [:]
    /// A picture read in the background has arrived.
    var onArrival: (() -> Void)?

    struct Revision: Equatable {
        var commit: String
        /// The document's folder in the repository ("" at the top).
        var folder: String
        var repository: URL
    }

    private struct Entry {
        var size: NSSize
        var modified: Date?
        var image: NSImage?
    }

    private static var entries: [String: Entry] = [:]
    /// Pictures read in the background, by what they were read for, and those that could not be had.
    private static var fetched: [String: URL] = [:]
    private static var failed: Set<String> = []
    private static var loading: [String: Task<URL?, Never>] = [:]
    private var waiting: Set<String> = []
    /// The most a picture read in the background may take.
    static let maxBytes = 25 * 1024 * 1024

    /// The file a reference names, if it is a file on this computer that exists, or one read for it that has arrived.
    func resolve(_ reference: String) -> URL? {
        let trimmed = reference.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.prefix(5).lowercased() == "data:" { return inlinePicture(trimmed) }
        let lower = trimmed.lowercased()
        if Self.isRemote(trimmed) {
            guard fetchesWeb, let url = URL(string: lower.hasPrefix("//") ? "https:" + trimmed : trimmed),
                  let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" else { return nil }
            return fetch("web \(url.absoluteString)", extension: url.pathExtension) { await Self.download(url) }
        }
        var path = trimmed
        if let cut = path.firstIndex(where: { $0 == "#" || $0 == "?" }) { path = String(path[..<cut]) }
        path = path.removingPercentEncoding ?? path
        if let revision, !lower.hasPrefix("file://") {
            guard let inRepository = Self.repositoryPath(path, folder: revision.folder) else { return nil }
            let object = "\(revision.commit):\(inRepository)", repository = revision.repository
            return fetch("git \(repository.absoluteString) \(object)", extension: (inRepository as NSString).pathExtension) {
                try? await Git.run(["cat-file", "blob", object], in: repository)
            }
        }
        let url: URL
        if path.hasPrefix("file://") {
            guard let parsed = URL(string: path) else { return nil }
            url = parsed
        } else if path.hasPrefix("/") {
            guard let root else { return nil }
            url = root.appendingPathComponent(String(path.dropFirst()))
        } else {
            guard let base else { return nil }
            url = base.appendingPathComponent(path)
        }
        let standard = url.standardizedFileURL
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: standard.path, isDirectory: &isDirectory), !isDirectory.boolValue else { return nil }
        return standard
    }

    static func isRemote(_ reference: String) -> Bool {
        let lower = reference.prefix(8).lowercased()
        return lower.hasPrefix("http://") || lower.hasPrefix("https://") || lower.hasPrefix("//") || lower.hasPrefix("data:")
    }

    /// A reference's path from the top of the repository: from the document's folder, or from the top when it
    /// starts with `/`. Nil when it would leave the repository.
    static func repositoryPath(_ path: String, folder: String) -> String? {
        let joined = path.hasPrefix("/") ? String(path.dropFirst()) : (folder.isEmpty ? path : folder + "/" + path)
        var parts: [Substring] = []
        for part in joined.split(separator: "/") where part != "." {
            if part == ".." {
                guard !parts.isEmpty else { return nil }
                parts.removeLast()
            } else {
                parts.append(part)
            }
        }
        return parts.isEmpty ? nil : parts.joined(separator: "/")
    }

    private static let folder: URL = {
        let folder = DiffLoader.scratchDirectory.appendingPathComponent("pictures")
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }()

    /// Where a picture read for `key` is kept: named by a digest of the key, with the extension the picture had.
    private static func file(for key: String, extension ext: String) -> URL {
        let digest = SHA256.hash(data: Data(key.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
        let kept = ext.count <= 5 && ext.allSatisfy { $0.isLetter || $0.isNumber } ? ext.lowercased() : ""
        return folder.appendingPathComponent(kept.isEmpty ? digest : digest + "." + kept)
    }

    /// A picture read in the background: its file once it has arrived, nil until then and when it cannot be had.
    private func fetch(_ key: String, extension ext: String, _ load: @escaping @Sendable () async -> Data?) -> URL? {
        if let url = Self.fetched[key] { return url }
        if Self.failed.contains(key) || waiting.contains(key) { return nil }
        waiting.insert(key)
        let task: Task<URL?, Never>
        if let running = Self.loading[key] {
            task = running
        } else {
            let file = Self.file(for: key, extension: ext), limit = Self.maxBytes
            task = Task.detached {
                guard let data = await load(), !data.isEmpty, data.count <= limit, (try? data.write(to: file)) != nil else { return nil }
                return file
            }
            Self.loading[key] = task
        }
        Task { [weak self] in
            let url = await task.value
            Self.loading[key] = nil
            if let url { Self.fetched[key] = url } else { Self.failed.insert(key) }
            self?.waiting.remove(key)
            if url != nil { self?.onArrival?() }
        }
        return nil
    }

    /// A picture written into its reference (`data:image/png;base64,…`), put in a file of its own.
    private func inlinePicture(_ reference: String) -> URL? {
        guard let comma = reference.firstIndex(of: ",") else { return nil }
        let header = reference[reference.index(reference.startIndex, offsetBy: 5)..<comma].lowercased()
        let ext = ["svg", "png", "gif", "jpeg", "webp", "bmp"].first { header.contains($0) } ?? ""
        let key = "data " + SHA256.hash(data: Data(reference.utf8)).map { String(format: "%02x", $0) }.joined()
        if let url = Self.fetched[key] { return url }
        guard !Self.failed.contains(key) else { return nil }
        var payload = String(reference[reference.index(after: comma)...])
        if payload.contains("…") {
            // The name of the data; one that is not known (yet) is no picture, and says nothing about the next try.
            guard let whole = data[payload] else { return nil }
            payload = whole
        }
        let picture = header.hasSuffix(";base64") ? Data(base64Encoded: payload, options: .ignoreUnknownCharacters) : payload.removingPercentEncoding.map { Data($0.utf8) }
        let file = Self.file(for: key, extension: ext)
        guard let picture, !picture.isEmpty, picture.count <= Self.maxBytes, (try? picture.write(to: file)) != nil else {
            Self.failed.insert(key)
            return nil
        }
        Self.fetched[key] = file
        return file
    }

    /// A picture from the web, without cookies, in 20 seconds at most.
    private nonisolated static func download(_ url: URL) async -> Data? {
        let session = URLSession(configuration: .ephemeral)
        defer { session.finishTasksAndInvalidate() }
        guard let (data, response) = try? await session.data(for: URLRequest(url: url, timeoutInterval: 20)),
              let status = (response as? HTTPURLResponse)?.statusCode, (200..<300).contains(status) else { return nil }
        return data
    }

    /// The picture's size in points, read from the start of the file.
    func size(of url: URL) -> NSSize? {
        entry(url)?.size
    }

    func image(at url: URL) -> NSImage? {
        guard var entry = entry(url) else { return nil }
        if let image = entry.image { return image }
        guard let image = NSImage(contentsOf: url) else { return nil }
        entry.image = image
        Self.entries[url.path] = entry
        return image
    }

    private func entry(_ url: URL) -> Entry? {
        let modified = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
        if let entry = Self.entries[url.path], entry.modified == modified { return entry }
        var size: NSSize?
        if let source = CGImageSourceCreateWithURL(url as CFURL, nil),
           let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
           let width = properties[kCGImagePropertyPixelWidth] as? CGFloat, let height = properties[kCGImagePropertyPixelHeight] as? CGFloat {
            // A picture taken on a 2x screen says so, and is shown at half its pixels.
            let dpi = properties[kCGImagePropertyDPIWidth] as? CGFloat ?? 72
            let scale: CGFloat = dpi >= 143 ? 2 : 1
            size = NSSize(width: width / scale, height: height / scale)
        } else if let image = NSImage(contentsOf: url), image.size.width > 0 {
            // What ImageIO does not read (SVG).
            size = image.size
        }
        guard let size, size.width > 0, size.height > 0 else { return nil }
        if Self.entries.count > 200 { Self.entries.removeAll() }
        let entry = Entry(size: size, modified: modified, image: nil)
        Self.entries[url.path] = entry
        return entry
    }
}

/// A badge whose address holds its text and colour: `…/badge/<label>-<message>-<color>`.
@MainActor
enum MarkdownBadge {
    static func parse(_ address: String) -> (label: String, message: String, color: UInt32)? {
        guard let components = URLComponents(string: address), let host = components.host?.lowercased(),
              host == "img.shields.io" || host == "shields.io" else { return nil }
        let path = components.percentEncodedPath
        guard let range = path.range(of: "/badge/") else { return nil }
        var rest = String(path[range.upperBound...])
        for suffix in [".svg", ".png"] where rest.hasSuffix(suffix) { rest = String(rest.dropLast(suffix.count)) }
        // "-" parts the fields, "--" is a dash, "__" an underscore, "_" a space.
        var fields: [String] = [""]
        let characters = Array(rest)
        var index = 0
        while index < characters.count {
            let character = characters[index]
            let next = index + 1 < characters.count ? characters[index + 1] : nil
            if character == "-", next == "-" {
                fields[fields.count - 1].append("-")
                index += 2
            } else if character == "_", next == "_" {
                fields[fields.count - 1].append("_")
                index += 2
            } else if character == "-" {
                fields.append("")
                index += 1
            } else {
                fields[fields.count - 1].append(character == "_" ? " " : character)
                index += 1
            }
        }
        fields = fields.map { $0.removingPercentEncoding ?? $0 }
        let label: String, message: String, colorName: String
        switch fields.count {
        case 2: (label, message, colorName) = ("", fields[0], fields[1])
        case 3: (label, message, colorName) = (fields[0], fields[1], fields[2])
        default: return nil
        }
        return (label, message, color(named: colorName))
    }

    private static func color(named name: String) -> UInt32 {
        let named: [String: UInt32] = [
            "brightgreen": 0x44CC11, "green": 0x97CA00, "yellowgreen": 0xA4A61D, "yellow": 0xDFB317, "orange": 0xFE7D37,
            "red": 0xE05D44, "blue": 0x007EC6, "lightgrey": 0x9F9F9F, "lightgray": 0x9F9F9F, "grey": 0x555555, "gray": 0x555555,
            "blueviolet": 0x8A2BE2, "success": 0x44CC11, "important": 0xFE7D37, "critical": 0xE05D44, "informational": 0x007EC6,
            "inactive": 0x9F9F9F, "black": 0x000000, "white": 0xFFFFFF, "purple": 0x800080, "pink": 0xFFC0CB,
        ]
        let lower = name.lowercased()
        if let value = named[lower] { return value }
        var hex = lower
        if hex.count == 3 { hex = hex.map { "\($0)\($0)" }.joined() }
        if hex.count == 6, let value = UInt32(hex, radix: 16) { return value }
        return 0x9F9F9F
    }

    static let font = NSFont.systemFont(ofSize: 11, weight: .medium)
    static let height: CGFloat = 20
    private static let padding: CGFloat = 6

    static func width(_ text: String) -> CGFloat {
        text.isEmpty ? 0 : ceil((text as NSString).size(withAttributes: [.font: font]).width) + padding * 2
    }

    static func size(label: String, message: String) -> NSSize {
        NSSize(width: width(label) + width(message), height: height)
    }

    static func draw(label: String, message: String, color: UInt32, in rect: NSRect) {
        let labelWidth = width(label)
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(roundedRect: rect, xRadius: 4, yRadius: 4).addClip()
        NSColor(srgbRed: 0x55 / 255, green: 0x55 / 255, blue: 0x55 / 255, alpha: 1).setFill()
        NSRect(x: rect.minX, y: rect.minY, width: labelWidth, height: rect.height).fill()
        let fill = NSColor(srgbRed: CGFloat((color >> 16) & 0xFF) / 255, green: CGFloat((color >> 8) & 0xFF) / 255,
                           blue: CGFloat(color & 0xFF) / 255, alpha: 1)
        fill.setFill()
        NSRect(x: rect.minX + labelWidth, y: rect.minY, width: rect.width - labelWidth, height: rect.height).fill()
        NSGraphicsContext.restoreGraphicsState()
        // Light badges (white, yellow) take dark text.
        let luminance = 0.299 * CGFloat((color >> 16) & 0xFF) + 0.587 * CGFloat((color >> 8) & 0xFF) + 0.114 * CGFloat(color & 0xFF)
        let lineHeight = ceil(font.ascender - font.descender)
        func text(_ string: String, x: CGFloat, color: NSColor) {
            guard !string.isEmpty else { return }
            let y = rect.minY + ((rect.height - lineHeight) / 2).rounded()
            (string as NSString).draw(at: NSPoint(x: x + padding, y: y), withAttributes: [.font: font, .foregroundColor: color])
        }
        text(label, x: rect.minX, color: .white)
        text(message, x: rect.minX + labelWidth, color: luminance > 170 ? NSColor(white: 0.2, alpha: 1) : .white)
    }
}
