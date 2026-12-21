import AppKit
import SwiftUI

/// A commit's message as it reads (#129), in its card and in the Log's 信息 tab: some Markdown in it is drawn, read by
/// the parser the Markdown editor uses. Line breaks and indentation stay as written. Lists show their markers and nest
/// by indentation; ATX headings, **bold**, *italic*, `code` and links (as their text) show as such. Everything else
/// (quotes, code blocks, tables, pictures, HTML) shows exactly as written, and so do `snake_case_names` and lone
/// asterisks, as the parser follows CommonMark. Emoji shortcodes show as their emoji, but in code.
///
/// Every place in what shows knows where it is in the message, so selected text is copied as written.
///
/// `windows/crates/ui/src/commit_message.rs` is the same for Windows and Linux (it counts bytes, this UTF-16 units).
enum CommitMessage {
    struct Style: OptionSet, Hashable {
        let rawValue: UInt8
        static let bold = Style(rawValue: 1)
        static let italic = Style(rawValue: 2)
        static let code = Style(rawValue: 4)
        static let link = Style(rawValue: 8)
    }

    /// A stretch of a line as it shows, and where it is in the message.
    struct Piece: Equatable {
        /// UTF-16 units of the line's text.
        var shown: Range<Int>
        /// What it shows, in the message.
        var source: Range<Int>
        /// With the markers that open and close what it is in (`**`, `` ` ``, `[`, `](url)`): copied with it when it
        /// is selected from its start or to its end.
        var outer: Range<Int>
        /// Shown as written, unit for unit; not an emoji standing for its shortcode.
        var exact: Bool
        var style: Style
    }

    struct Line: Equatable {
        /// The line in the message, without its line break.
        var source: Range<Int>
        /// How deep in lists it is: its text starts that many steps in.
        var level: Int
        /// What stands in the step before its text: a bullet, or the item's number as written.
        var marker: String?
        /// The level of the ATX heading it is, or 0.
        var heading: Int
        var text: String
        /// The text's length in UTF-16 units.
        var length: Int
        var pieces: [Piece]

        /// Where a place in the line's text is in the message: as the start of what is selected (`end` false) or as
        /// its end. Selected to its end, what closes the line comes along (a heading's closing `#`s).
        func sourceAt(_ offset: Int, end: Bool) -> Int {
            if offset <= 0 { return end ? source.lowerBound : (pieces.first?.outer.lowerBound ?? source.lowerBound) }
            if offset >= length { return source.upperBound }
            let found = end ? pieces.first { $0.shown.lowerBound < offset && offset <= $0.shown.upperBound }
                            : pieces.first { $0.shown.lowerBound <= offset && offset < $0.shown.upperBound }
            guard let p = found else { return end ? source.upperBound : source.lowerBound }
            if !end && offset == p.shown.lowerBound { return p.outer.lowerBound }
            if end && offset == p.shown.upperBound { return p.outer.upperBound }
            if p.exact { return p.source.lowerBound + (offset - p.shown.lowerBound) }
            return end ? p.source.upperBound : p.source.lowerBound
        }
    }

    /// A message's first line, which a commit's card shows as its title, and the rest without the blank lines it
    /// starts with (#55). Not git's subject (`%s`): that is the whole first paragraph, so a message whose list starts
    /// on the line after its title would have its list in the title (#129).
    static func titleAndBody(of message: String) -> (title: String, body: String) {
        let text = message.replacingOccurrences(of: "\r\n", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        var lines = text.split(separator: "\n", omittingEmptySubsequences: false)[...]
        guard let title = lines.popFirst() else { return ("", "") }
        // The body's own indentation stays: only whole blank lines go.
        while let first = lines.first, first.trimmingCharacters(in: .whitespaces).isEmpty { lines.removeFirst() }
        return (title.trimmingCharacters(in: .whitespaces), lines.joined(separator: "\n"))
    }

    /// The text of `message` between two places in its lines (line, offset in its text), as written.
    static func sourceText(_ message: String, lines: [Line], from: (Int, Int), to: (Int, Int)) -> String {
        let (from, to) = from <= to ? (from, to) : (to, from)
        guard lines.indices.contains(from.0), lines.indices.contains(to.0) else { return "" }
        let units = Array(message.utf16)
        let first = lines[from.0]
        // A line selected from its start to its end or past it comes with what stands before its text: its list
        // marker, its indentation, a heading's `#`s.
        let whole = from.1 == 0 && (to.0 > from.0 || to.1 >= first.length)
        let start = whole ? first.source.lowerBound : first.sourceAt(from.1, end: false)
        let end = min(lines[to.0].sourceAt(to.1, end: true), units.count)
        guard start < end else { return "" }
        return String(decoding: units[start..<end], as: UTF16.self)
    }

    /// The lines of `message` as they show.
    static func render(_ message: String) -> [Line] {
        let t = Array(message.utf16)
        let doc = MarkdownDocument.parse(t)
        let spans = doc.spans
        var out: [Line] = []
        out.reserveCapacity(doc.lines.count)
        // Spans that started on an earlier line or this one and may reach into it: spans are in the order they start.
        var next = 0
        var reaching: [Int] = []
        for line in doc.lines {
            let range = line.range
            while next < spans.count, spans[next].range.lowerBound < max(range.upperBound, range.lowerBound + 1) {
                reaching.append(next)
                next += 1
            }
            reaching.removeAll { spans[$0].range.upperBound <= range.lowerBound }
            var code = false, rendered = false
            switch line.kind {
            case .code, .fenceOpen, .fenceClose: code = true
            case .paragraph, .heading: rendered = line.quoteDepth == 0
            default: break
            }
            if !rendered {
                let whole = range.isEmpty ? [] : [Stretch(source: range, outer: range, style: [], emoji: !code)]
                out.append(lineOf(range, level: 0, marker: nil, heading: 0, t, whole))
                continue
            }
            let listPrefixes = line.prefixes.filter { if case .quote = $0 { return false } else { return true } }.count
            // A line that carries on the item above without its indentation is as deep as the line above.
            let level = listPrefixes == 0 && line.listDepth > 0 ? (out.last?.level ?? 0) : listPrefixes
            var marker: String?
            var start = line.prefixes.last?.range.upperBound ?? range.lowerBound
            for prefix in line.prefixes.reversed() {
                guard case let .item(_, m, ordered, _, task) = prefix else { continue }
                marker = ordered ? String(decoding: t[m], as: UTF16.self) : bullet(level)
                // A task's box shows as written.
                if let task, case .item? = line.prefixes.last { start = task.box.lowerBound }
                break
            }
            var end = range.upperBound, heading = 0
            // A heading underlined with `===` or `---` is not one of these: its line shows as running text.
            if case let .heading(h, m, closing) = line.kind, !m.isEmpty {
                heading = h
                start = min(m.upperBound, range.upperBound)
                if !closing.isEmpty { end = max(closing.lowerBound, start) }
            }
            let content = min(start, end)..<end
            out.append(lineOf(range, level: level, marker: marker, heading: heading, t, styled(content, spans: reaching.map { spans[$0] })))
        }
        return out
    }

    private static func bullet(_ level: Int) -> String {
        switch level {
        case ...1: return "•"
        case 2: return "◦"
        default: return "▪"
        }
    }

    /// A stretch of the message to show, before its text is put together.
    private struct Stretch {
        var source: Range<Int>
        var outer: Range<Int>
        var style: Style
        /// Whether shortcodes in it show as emoji: not in code.
        var emoji: Bool
    }

    private static func lineOf(_ source: Range<Int>, level: Int, marker: String?, heading: Int, _ t: [UInt16], _ stretches: [Stretch]) -> Line {
        var text: [UInt16] = []
        var pieces: [Piece] = []
        for s in stretches {
            let codes = s.emoji ? CommitEmoji.shortcodes(t[s.source]) : []
            // Plain text between the emoji, the emoji themselves.
            var parts: [(Range<Int>, Substring?)] = []
            var at = s.source.lowerBound
            for (r, emoji) in codes {
                if r.lowerBound > at { parts.append((at..<r.lowerBound, nil)) }
                parts.append((r, emoji))
                at = r.upperBound
            }
            if at < s.source.upperBound || parts.isEmpty { parts.append((at..<s.source.upperBound, nil)) }
            for (k, (r, emoji)) in parts.enumerated() {
                let begin = text.count
                if let emoji { text.append(contentsOf: emoji.utf16) } else { text.append(contentsOf: t[r]) }
                let outer = (k == 0 ? s.outer.lowerBound : r.lowerBound)..<(k + 1 == parts.count ? s.outer.upperBound : r.upperBound)
                pieces.append(Piece(shown: begin..<text.count, source: r, outer: outer, exact: emoji == nil, style: s.style))
            }
        }
        return Line(source: source, level: level, marker: marker, heading: heading,
                    text: String(decoding: text, as: UTF16.self), length: text.count, pieces: pieces)
    }

    /// `content` with the markers of its bold, italic, code and links left out, each stretch in its style.
    private static func styled(_ content: Range<Int>, spans all: [MarkdownDocument.Span]) -> [Stretch] {
        guard !content.isEmpty else { return [] }
        let spans = all.filter { $0.range.lowerBound < content.upperBound && $0.range.upperBound > content.lowerBound }
        // What shows as written whatever is inside it.
        let literal = spans.filter { [.image, .html, .math, .autolink, .footnote].contains($0.kind) }.map(\.range)
        let insideLiteral = { (r: Range<Int>) in literal.contains { $0.lowerBound <= r.lowerBound && r.upperBound <= $0.upperBound } }
        let clip = { (r: Range<Int>) -> Range<Int> in
            let low = max(r.lowerBound, content.lowerBound)
            return low..<max(low, min(r.upperBound, content.upperBound))
        }
        // Markers left out: the range, and whether it opens what follows.
        var hidden: [(Range<Int>, Bool)] = []
        var styledRanges: [(Range<Int>, Style)] = []
        for span in spans {
            let style: Style
            switch span.kind {
            case .strong: style = .bold
            case .emphasis: style = .italic
            case .code: style = .code
            case .link: style = .link
            default: continue
            }
            if insideLiteral(span.range) { continue }
            for (r, opens) in [(span.open, true), (span.close, false)] {
                let r = clip(r)
                if !r.isEmpty { hidden.append((r, opens)) }
            }
            let r = clip(span.content)
            if !r.isEmpty { styledRanges.append((r, style)) }
        }
        var cuts = Set([content.lowerBound, content.upperBound])
        for (r, _) in hidden { cuts.insert(r.lowerBound); cuts.insert(r.upperBound) }
        for (r, _) in styledRanges { cuts.insert(r.lowerBound); cuts.insert(r.upperBound) }
        let points = cuts.sorted()
        var stretches: [Stretch] = []
        for (a, b) in zip(points, points.dropFirst()) {
            let r = a..<b
            if r.isEmpty || hidden.contains(where: { $0.0.lowerBound <= r.lowerBound && r.upperBound <= $0.0.upperBound }) { continue }
            var style: Style = []
            for (s, add) in styledRanges where s.lowerBound <= r.lowerBound && r.upperBound <= s.upperBound { style.formUnion(add) }
            if let last = stretches.last, last.source.upperBound == r.lowerBound, last.style == style {
                stretches[stretches.count - 1].source = last.source.lowerBound..<r.upperBound
                stretches[stretches.count - 1].outer = last.outer.lowerBound..<r.upperBound
            } else {
                stretches.append(Stretch(source: r, outer: r, style: style, emoji: !style.contains(.code)))
            }
        }
        // Each marker is copied with the text it opens or closes.
        for (h, opens) in hidden {
            let after = stretches.firstIndex { $0.source.lowerBound >= h.upperBound }
            let before = stretches.lastIndex { $0.source.upperBound <= h.lowerBound }
            if let i = after, opens || before == nil {
                stretches[i].outer = min(stretches[i].outer.lowerBound, h.lowerBound)..<stretches[i].outer.upperBound
            } else if let i = before {
                stretches[i].outer = stretches[i].outer.lowerBound..<max(stretches[i].outer.upperBound, h.upperBound)
            }
        }
        return stretches
    }
}

// MARK: - On screen

/// The message laid out as attributed text, and where each line's text starts in it.
@MainActor
struct CommitMessageText {
    enum Tone { case primary, secondary }

    let message: String
    let lines: [CommitMessage.Line]
    let string: NSAttributedString
    /// Where each line's text starts, after its marker.
    let starts: [Int]
    /// Where each line's paragraph starts, its marker included.
    let paragraphs: [Int]

    /// How far each level of a list stands in, and how far from its text a marker ends.
    static func step(_ size: CGFloat) -> CGFloat { (size * 1.75).rounded() }

    init(message: String, lines: [CommitMessage.Line], size: CGFloat, weight: NSFont.Weight, tone: Tone) {
        self.message = message
        self.lines = lines
        let color = tone == .primary ? Palette.textPrimary : Palette.textSecondary
        let chip = Palette.chip
        let result = NSMutableAttributedString()
        var starts: [Int] = [], paragraphs: [Int] = []
        let step = Self.step(size), gap = (size * 0.4).rounded()
        for (index, line) in lines.enumerated() {
            let base = line.heading > 0 ? Self.headingFont(size: size, weight: weight, level: line.heading)
                                        : NSFont.systemFont(ofSize: size, weight: weight)
            let style = NSMutableParagraphStyle()
            style.lineBreakMode = .byWordWrapping
            let x = step * CGFloat(line.level)
            var prefix = ""
            if let marker = line.marker {
                // Its right edge a little before the text.
                style.firstLineHeadIndent = max(0, x - step)
                style.tabStops = [NSTextTab(textAlignment: .right, location: max(1, x - gap)), NSTextTab(textAlignment: .left, location: x)]
                prefix = "\t" + marker + "\t"
            } else {
                style.firstLineHeadIndent = x
                style.tabStops = []
            }
            style.defaultTabInterval = step
            style.headIndent = x
            let paragraphStart = result.length
            paragraphs.append(paragraphStart)
            let attributes: [NSAttributedString.Key: Any] = [.font: base, .foregroundColor: color, .paragraphStyle: style]
            result.append(NSAttributedString(string: prefix, attributes: attributes))
            starts.append(result.length)
            let text = NSMutableAttributedString(string: line.text, attributes: attributes)
            for piece in line.pieces where !piece.style.isEmpty {
                let range = NSRange(location: piece.shown.lowerBound, length: piece.shown.count)
                var font = base
                if piece.style.contains(.code) {
                    let mono = MonospaceFonts.font(family: Settings.shared.codeFontFamily, size: (size * 0.9).rounded())
                    font = piece.style.contains(.bold) || line.heading > 0 ? NSFontManager.shared.convert(mono, toHaveTrait: .boldFontMask) : mono
                    text.addAttribute(.backgroundColor, value: chip, range: range)
                } else {
                    if piece.style.contains(.bold) { font = NSFont.systemFont(ofSize: base.pointSize, weight: .bold) }
                    if piece.style.contains(.italic) {
                        let descriptor = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(.italic))
                        font = NSFont(descriptor: descriptor, size: font.pointSize) ?? font
                    }
                }
                text.addAttribute(.font, value: font, range: range)
                if piece.style.contains(.link) { text.addAttribute(.foregroundColor, value: Palette.accent, range: range) }
            }
            result.append(text)
            if index + 1 < lines.count { result.append(NSAttributedString(string: "\n", attributes: attributes)) }
        }
        string = result
        self.starts = starts
        self.paragraphs = paragraphs
    }

    private static func headingFont(size: CGFloat, weight: NSFont.Weight, level: Int) -> NSFont {
        let factors: [CGFloat] = [1.3, 1.17, 1.08, 1, 1, 1]
        let heavier: NSFont.Weight = level <= 2 ? .bold : .semibold
        return NSFont.systemFont(ofSize: (size * factors[min(max(level, 1), 6) - 1]).rounded(),
                                 weight: weight.rawValue > heavier.rawValue ? weight : heavier)
    }

    /// The line and the offset in its text of a place in the string.
    func place(_ location: Int) -> (Int, Int) {
        guard !lines.isEmpty else { return (0, 0) }
        var low = 0, high = paragraphs.count - 1
        while low < high {
            let mid = (low + high + 1) / 2
            if paragraphs[mid] <= location { low = mid } else { high = mid - 1 }
        }
        return (low, min(max(0, location - starts[low]), lines[low].length))
    }

    /// What `range` of the string stands for in the message, as written.
    func source(of range: NSRange) -> String {
        CommitMessage.sourceText(message, lines: lines, from: place(range.location), to: place(range.location + range.length))
    }
}

/// The text view a message is drawn by: copied, the selection is the message as written.
final class CommitMessageTextView: NSTextView {
    private(set) var shown: CommitMessageText?
    private var key: (String, CGFloat, NSFont.Weight, CommitMessageText.Tone, Int)?
    private var most = Int.max

    static func make(selectable: Bool) -> CommitMessageTextView {
        let view = CommitMessageTextView()
        view.isEditable = false
        view.isSelectable = selectable
        view.drawsBackground = false
        view.isRichText = true
        view.importsGraphics = false
        view.textContainerInset = .zero
        view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = true
        // Touching layoutManager opts into TextKit 1, where non-contiguous layout skips off-screen paragraphs.
        view.layoutManager?.allowsNonContiguousLayout = true
        return view
    }

    /// Shows `message`, at most its first `most` lines; nothing happens when it is what shows already.
    func show(_ message: String, size: CGFloat, weight: NSFont.Weight = .regular, tone: CommitMessageText.Tone = .primary, most: Int = .max) -> Bool {
        if let key, key.0 == message, key.1 == size, key.2 == weight, key.3 == tone, key.4 == most { return false }
        key = (message, size, weight, tone, most)
        self.most = most
        refresh()
        return true
    }

    private func refresh() {
        guard let key else { return }
        let lines = Array(CommitMessage.render(key.0).prefix(key.4))
        let text = CommitMessageText(message: key.0, lines: lines, size: key.1, weight: key.2, tone: key.3)
        shown = text
        textStorage?.setAttributedString(text.string)
        setSelectedRange(NSRange(location: 0, length: 0))
    }

    /// How tall the text is `width` wide.
    func height(width: CGFloat) -> CGFloat {
        guard let container = textContainer, let manager = layoutManager else { return 0 }
        if abs(container.containerSize.width - width) > 0.5 {
            container.containerSize = NSSize(width: width, height: .greatestFiniteMagnitude)
        }
        manager.ensureLayout(for: container)
        return ceil(manager.usedRect(for: container).height)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        NotificationCenter.default.removeObserver(self, name: .difSchemeChanged, object: nil)
        if window != nil {
            NotificationCenter.default.addObserver(self, selector: #selector(schemeChanged), name: .difSchemeChanged, object: nil)
        }
    }

    @objc private func schemeChanged() {
        refresh()
        needsDisplay = true
    }

    override var writablePasteboardTypes: [NSPasteboard.PasteboardType] { [.string] }

    override func writeSelection(to pboard: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> Bool {
        guard let shown, selectedRange().length > 0 else { return false }
        let text = shown.source(of: selectedRange())
        pboard.declareTypes([.string], owner: nil)
        return pboard.setString(text, forType: .string)
    }
}

/// A message drawn as it reads, as tall as it is at the width it is given.
struct CommitMessageLabel: NSViewRepresentable {
    var message: String
    var size: CGFloat
    var weight: NSFont.Weight = .regular
    var tone: CommitMessageText.Tone = .primary
    var selectable = false
    /// The most lines shown.
    var most = Int.max

    func makeNSView(context: Context) -> CommitMessageTextView {
        let view = CommitMessageTextView.make(selectable: selectable)
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        _ = view.show(message, size: size, weight: weight, tone: tone, most: most)
        return view
    }

    func updateNSView(_ view: CommitMessageTextView, context: Context) {
        view.isSelectable = selectable
        if view.show(message, size: size, weight: weight, tone: tone, most: most) { view.invalidateIntrinsicContentSize() }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: CommitMessageTextView, context: Context) -> CGSize? {
        let width = proposal.width.map { $0.isFinite ? max(1, $0) : 100_000 } ?? 100_000
        let height = nsView.height(width: width)
        let used = nsView.layoutManager.flatMap { manager in nsView.textContainer.map { manager.usedRect(for: $0).width } } ?? width
        return CGSize(width: proposal.width?.isFinite == true ? width : ceil(used), height: height)
    }
}
