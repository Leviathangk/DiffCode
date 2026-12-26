import AppKit

/// How a Markdown file is shown (#42).
enum MarkdownMode: String, CaseIterable {
    /// As text, like any other file.
    case source
    /// The text and, beside it, the same text as it reads.
    case split
    /// As it reads, edited in place.
    case rendered
}

/// A place of the rendered view to go to.
enum MarkdownPlace: Equatable {
    /// This line in view, with the caret on it.
    case line(Int)
    /// This line in view as its file is opened. What is typed goes there, but the page shows as it reads: nobody has put the
    /// caret anywhere yet.
    case start(Int)
    /// This line at the top of what shows, and how far into it the top is. The caret, too, as for `start`.
    case top(line: Int, fraction: CGFloat)
}

/// Where a file was scrolled to when it was left (#120).
struct ViewerPlace: Equatable {
    /// The code view's.
    var origin: CGPoint
    /// The rendered view's, when that was all that showed.
    var page: MarkdownPlace?
}

/// Markdown shown as it reads: the rendered view is a second view of the text the code view holds. What is typed
/// in it goes through the same editing session, so undo, saving and the diff are the ones every file has.
extension ViewerModel {
    static let markdownExtensions: Set<String> = ["md", "markdown", "mdown", "mkd", "mkdn"]

    static func isMarkdown(path: String) -> Bool {
        markdownExtensions.contains((path as NSString).pathExtension.lowercased())
    }

    /// Whether the text on screen has the keyboard: in the code view or, for Markdown, in the rendered one.
    var hasKeyboard: Bool {
        guard let container, let responder = container.window?.firstResponder else { return false }
        return responder === container.canvas || responder === container.incoming || responder === markdownView?.textView
    }

    /// Decides how the document now on screen is shown, and shows it.
    func refreshMarkdown() {
        var mode: MarkdownMode?
        // In three panes (#178) it is text: there the lines are what is merged. Only some of a file's lines (#206) are no page.
        if let request, let doc = document, case .text = doc.content, doc.threeWay == nil, doc.right.numbers == nil, Self.isMarkdown(path: request.path) {
            let stored = doc.isPlainFile ? settings.markdownFileView : settings.markdownDiffView
            mode = MarkdownMode(rawValue: stored) ?? (doc.isPlainFile ? .rendered : .source)
        }
        if mode != markdownMode { markdownMode = mode }
        if mode == nil {
            markdownDocument = nil
            markdownFile = nil
        }
        syncMarkdown()
    }

    /// The user picks how Markdown is shown; the choice is kept for files on their own and for diffs apart.
    func setMarkdownMode(_ mode: MarkdownMode) {
        guard markdownMode != nil, mode != markdownMode, let doc = document else { return }
        if doc.isPlainFile { settings.markdownFileView = mode.rawValue } else { settings.markdownDiffView = mode.rawValue }
        settings.save()
        let hadKeyboard = hasKeyboard
        // Where the reader was stays in view.
        let top = markdownMode == .rendered ? markdownView?.textView.topLinePosition() : container?.canvas.topLinePosition()
        // A page made for it goes there itself, once it is there.
        pendingMarkdownPlace = mode == .rendered && markdownView == nil ? top.map { .top(line: $0.line, fraction: $0.fraction) } : nil
        markdownMode = mode
        syncMarkdown()
        DispatchQueue.main.async { [weak self] in
            guard let self, self.markdownMode == mode else { return }
            if let top {
                self.isFollowingScroll = true
                self.markdownView?.layoutSubtreeIfNeeded()
                self.markdownView?.textView.scroll(toLine: top.line, fraction: top.fraction)
                self.scrollCanvas(toLine: top.line, fraction: top.fraction)
                self.isFollowingScroll = false
            }
            if hadKeyboard { self.focusCanvas() }
        }
    }

    /// Rendered, then both, then the text, and round again.
    func cycleMarkdownMode() {
        guard let mode = markdownMode else { return }
        switch mode {
        case .rendered: setMarkdownMode(.split)
        case .split: setMarkdownMode(.source)
        case .source: setMarkdownMode(.rendered)
        }
    }

    func attachMarkdown(_ view: MarkdownView) {
        markdownView = view
        markdownDocument = nil
        markdownFile = nil
        let text = view.textView
        text.onEdit = { [weak self] edit in self?.applyMarkdownEdit(edit) ?? false }
        text.onOpenLink = { [weak self] link in self?.openMarkdownLink(link) }
        text.onSelectionChange = { [weak self] in self?.markdownSelectionChanged() }
        text.onExit = { [weak self] in
            guard let self else { return }
            if self.findVisible { self.hideFind() } else { self.onExit?() }
        }
        text.onOutline = { [weak self] in self?.onShowOutline?() }
        text.onExport = { [weak self] format in self?.onExportMarkdown?(format) }
        text.onFiles = { [weak self] over, dropped in self?.onFiles?(over, dropped) }
        view.onScrolled = { [weak self] in self?.markdownDidScroll() }
        view.onUserScroll = { [weak self] in self?.detachedFromFocus = true }
        container?.onScrolled = { [weak self] in self?.canvasDidScroll() }
        applyMarkdownLook()
        syncMarkdown()
        // Beside the code view it starts where that one is.
        if markdownMode == .split {
            pendingMarkdownPlace = nil
            view.whenLaidOut { [weak self] in self?.canvasDidScroll() }
        } else {
            settleMarkdown()
        }
        // In a file's own window the page comes after the text beneath it was given the keyboard, and takes it over.
        guard isStandalone else { return }
        DispatchQueue.main.async { [weak self, weak view] in
            guard let self, let view, self.markdownView === view, self.markdownMode == .rendered, self.hasKeyboard else { return }
            self.focusCanvas()
        }
    }

    func applyMarkdownLook() {
        guard let text = markdownView?.textView else { return }
        let dark = text.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        text.setLook(theme: MarkdownTheme(dark: dark), metrics: MarkdownMetrics(codeSize: settings.fontSize, codeFamily: settings.codeFontFamily))
        text.fetchesWebPictures = settings.markdownWebPictures
    }

    /// Whether rendered Markdown fetches pictures from the web (a setting, off by default).
    func setWebPictures(_ on: Bool) {
        guard settings.markdownWebPictures != on else { return }
        settings.markdownWebPictures = on
        settings.save()
        applyMarkdownLook()
    }

    /// Puts the text on screen into the rendered view, with what changed in it and whether it can be typed in.
    /// - Parameter takingCaret: the text was changed through the code view (an undo, say), which left its caret
    ///   where the change is: the rendered view's caret goes there too.
    func syncMarkdown(takingCaret: Bool = false) {
        guard let view = markdownView, let mode = markdownMode, mode != .source, let doc = document, let request else { return }
        let text = view.textView
        // A page that is only read does not hold what would keep the window from answering (`MarkdownExcerpt`).
        let excerpt = editor == nil ? MarkdownExcerpt(doc.right.lines) : nil
        let source = excerpt?.text ?? doc.right.lines.joined(separator: "\n")
        text.excerpt = excerpt
        if markdownDocument !== doc {
            markdownDocument = doc
            // A commit's version (and a file at a commit, #119) shows the pictures of the same commit, read with git (on the other computer too, for a
            // repository there); otherwise they are read from this computer's working tree.
            var revision: MarkdownImages.Revision?
            if let hash = request.commitShown {
                revision = .init(commit: hash, folder: (request.path as NSString).deletingLastPathComponent, repository: request.root)
            }
            if let shown = markdownFile, shown.root == request.root, shown.path == request.path {
                // The same file read again (a commit moved what it is compared with, say): the caret stays in its
                // text and the page where it was.
                isSyncingMarkdown = true
                text.syncSource(source)
                text.setPictureRevision(revision)
                isSyncingMarkdown = false
            } else {
                markdownFile = (request.root, request.path)
                let file = request.root.appendingPathComponent(request.path)
                let local = request.root.isFileURL && !request.root.isSSH
                text.setSource(source, base: local ? file.deletingLastPathComponent() : nil, root: local ? request.root : nil, revision: revision)
                text.scroll(toLine: 0, fraction: 0)
            }
        } else if text.source != source {
            let wanted = takingCaret && !isApplyingMarkdownEdit ? container?.canvas.editSelection : nil
            isSyncingMarkdown = true
            text.syncSource(source)
            if let wanted, text.hasKeyboard, !text.isComposing {
                let anchor = text.offset(of: wanted.anchor), head = text.offset(of: wanted.head)
                let range = NSRange(location: min(anchor, head), length: abs(head - anchor))
                if range != text.selectedRange() { text.setSelectedRange(range) }
                text.scrollRangeToVisible(range)
            }
            isSyncingMarkdown = false
        }
        let editable = editor != nil
        if text.isEditable != editable { text.isEditable = editable }
        var changes: [MarkdownChange] = []
        if !doc.isPlainFile {
            for hunk in doc.hunks {
                let lines = hunk.rightStart..<(hunk.rightStart + hunk.rightCount)
                changes.append(MarkdownChange(lines: lines, kind: hunk.kind == .added ? .added : hunk.kind == .deleted ? .deleted : .modified))
            }
        }
        text.changes = changes
    }

    // MARK: Typing

    /// The code view's caret follows the rendered view's, so that what works from the caret (opening the file in an
    /// editor at its line, the line number copied with the path) works from either, and a run of typing ends where
    /// the caret is moved away.
    private func markdownSelectionChanged() {
        guard !isSyncingMarkdown, !isApplyingMarkdownEdit, let text = markdownView?.textView, !text.isComposing,
              let canvas = container?.canvas, let editor, canvas.editor === editor, editor.marked == nil else { return }
        let selection = text.selectedRange()
        editor.closeGroup()
        canvas.setSelection((text.position(of: selection.location), text.position(of: NSMaxRange(selection))))
    }

    /// A change typed in the rendered view becomes a change of the text being edited.
    private func applyMarkdownEdit(_ edit: MarkdownEdit) -> Bool {
        guard let editor, let canvas = container?.canvas, canvas.editor === editor, editor.marked == nil,
              markdownView?.textView.excerpt == nil else { return false }
        let lines = editor.buffer.lines
        func position(_ offset: Int) -> TextPosition {
            var left = offset
            for (row, line) in lines.enumerated() {
                let length = (line as NSString).length
                if left <= length { return TextPosition(row: row, column: left) }
                left -= length + 1
            }
            return TextPosition(row: max(0, lines.count - 1), column: (lines.last.map { ($0 as NSString).length }) ?? 0)
        }
        let replacement = edit.replacement
        let kind: EditorSession.Kind
        if edit.range.length == 0, !replacement.contains("\n"), (replacement as NSString).length <= 8 {
            kind = .typing
        } else if replacement.isEmpty, edit.range.length <= 2 {
            kind = .deleting
        } else {
            kind = .other
        }
        let before: EditorSession.Selection = (position(edit.before.location), position(NSMaxRange(edit.before)))
        isApplyingMarkdownEdit = true
        canvas.applyRenderedEdit(from: position(edit.range.location), to: position(NSMaxRange(edit.range)), text: replacement, kind: kind, before: before)
        isApplyingMarkdownEdit = false
        // The code view's caret is where this one's is, so that undo comes back to the right place.
        if let text = markdownView?.textView {
            let selection = edit.after
            canvas.setSelection((text.position(of: selection.location), text.position(of: NSMaxRange(selection))))
        }
        return true
    }

    // MARK: Links

    private func openMarkdownLink(_ link: String) {
        let trimmed = link.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty, let request else { return }
        if let url = URL(string: trimmed), let scheme = url.scheme?.lowercased(), ["http", "https", "mailto"].contains(scheme) {
            NSWorkspace.shared.open(url)
            return
        }
        if trimmed.hasPrefix("#") {
            // A heading of this file, by the anchor GitHub gives it.
            let fragment = String(trimmed.dropFirst())
            let name = (fragment.removingPercentEncoding ?? fragment).lowercased()
            let wanted = name.hasPrefix("user-content-") ? String(name.dropFirst("user-content-".count)) : name
            if let entry = markdownOutline().entries.first(where: { $0.anchor == wanted }) { goToHeading(line: entry.line) }
            return
        }
        guard !trimmed.contains("://") else { return }
        // A file of the repository opens here.
        var path = trimmed
        if let cut = path.firstIndex(where: { $0 == "#" || $0 == "?" }) { path = String(path[..<cut]) }
        path = path.removingPercentEncoding ?? path
        let folder = (request.path as NSString).deletingLastPathComponent
        let joined = path.hasPrefix("/") ? String(path.dropFirst()) : (folder as NSString).appendingPathComponent(path)
        if let onOpenLinkedFile {
            onOpenLinkedFile(request.root.appendingPathComponent(joined).standardizedFileURL)
            return
        }
        let standard = (joined as NSString).standardizingPath
        guard !standard.isEmpty, !standard.hasPrefix("..") else { return }
        onOpenRepositoryFile?(standard)
    }

    // MARK: Outline

    /// A heading of the Markdown file on screen, as the outline lists it.
    struct OutlineEntry: Equatable {
        var line: Int
        var level: Int
        var title: String
        var anchor: String
    }

    /// The headings of the Markdown file on screen, and the index of the one the reader is in: the last one at or
    /// above the caret in the rendered view, or above the top of the code view.
    func markdownOutline() -> (entries: [OutlineEntry], current: Int?) {
        guard markdownMode != nil, let doc = document, case .text = doc.content else { return ([], nil) }
        let page = markdownMode != .source ? markdownView?.textView : nil
        let text: [UInt16]
        let parsed: MarkdownDocument
        if let page {
            text = Array(page.source.utf16)
            parsed = page.document
        } else {
            text = Array(doc.right.lines.joined(separator: "\n").utf16)
            parsed = MarkdownDocument.parse(text)
        }
        let anchors = parsed.headingAnchors(in: text)
        let entries = parsed.headings.enumerated().map { index, heading in
            OutlineEntry(line: heading.line, level: heading.level, title: parsed.plainText(heading.text, in: text), anchor: anchors[index])
        }
        let here: Int
        if let page, markdownMode == .rendered {
            here = parsed.lineIndex(at: page.selectedRange().location)
        } else {
            here = container?.canvas.topLinePosition().line ?? 0
        }
        return (entries, entries.lastIndex { $0.line <= here })
    }

    /// Goes to a heading: its line near the top of the page and of the code view, with the caret at its start.
    func goToHeading(line: Int) {
        guard let container, let doc = document, case .text = doc.content, doc.right.lines.indices.contains(line) else { return }
        container.canvas.placeCaret(line: line)
        container.canvas.focusLine = (.right, line)
        container.scroll(toRow: container.canvas.row(forLine: line, side: .right), fraction: 0.08, animated: false)
        detachedFromFocus = true
        guard let text = markdownView?.textView, let mode = markdownMode, mode != .source, text.document.lines.indices.contains(line) else { return }
        if mode == .rendered {
            isSyncingMarkdown = true
            text.setSelectedRange(NSRange(location: text.document.lines[line].textStart, length: 0))
            isSyncingMarkdown = false
        }
        guard let rect = text.lineRect(line) else { return }
        isFollowingScroll = true
        text.scroll(NSPoint(x: 0, y: max(0, rect.minY + text.textContainerOrigin.y - text.visibleRect.height * 0.08)))
        isFollowingScroll = false
    }

    // MARK: Finding

    /// Marks in the rendered view what Find found in the text it shows.
    func showMarkdownMatches(_ matches: [SearchMatch], current: Int, reveal: Bool) {
        guard let text = markdownView?.textView, let mode = markdownMode, mode != .source else { return }
        func range(_ match: SearchMatch, isCurrent: Bool = false) -> NSRange? {
            guard match.side == .right else { return nil }
            var columns = match.range
            if let excerpt = text.excerpt {
                // In what the page leaves out, only the match Find is at is marked: on what stands for it.
                let place = excerpt.place(of: columns, line: match.line)
                guard place.held || isCurrent else { return nil }
                columns = place.columns
            }
            let start = text.offset(of: TextPosition(row: match.line, column: columns.lowerBound))
            return NSRange(location: start, length: columns.count)
        }
        let currentRange = current >= 0 && current < matches.count ? range(matches[current], isCurrent: true) : nil
        text.showMatches(matches.compactMap { range($0) }, current: currentRange, reveal: reveal)
    }

    // MARK: Scrolling together

    /// Brings a line of the text into view in the rendered view, with the caret on it when that view is all that shows.
    func revealInMarkdown(line: Int) { showInMarkdown(.line(line)) }

    /// Brings the rendered view to a place: at once, or as soon as it is there and has its size.
    func showInMarkdown(_ place: MarkdownPlace) {
        guard let mode = markdownMode, mode != .source else { return }
        pendingMarkdownPlace = place
        settleMarkdown()
    }

    private func settleMarkdown() {
        guard let view = markdownView else { return }
        view.whenLaidOut { [weak self, weak view] in
            guard let self, let view, view === self.markdownView, let place = self.pendingMarkdownPlace else { return }
            self.pendingMarkdownPlace = nil
            self.go(to: place, in: view.textView)
        }
    }

    private func go(to place: MarkdownPlace, in text: MarkdownTextView) {
        guard let mode = markdownMode, mode != .source, !text.document.lines.isEmpty else { return }
        // Lines taken away at the end of the text are marked at its last line.
        func shown(_ line: Int) -> Int { min(max(0, line), text.document.lines.count - 1) }
        switch place {
        case .line(let line):
            if mode == .rendered {
                isSyncingMarkdown = true
                text.setSelectedRange(NSRange(location: text.document.lines[shown(line)].textStart, length: 0))
                isSyncingMarkdown = false
            }
            text.reveal(line: shown(line))
        case .start(let line):
            text.restCaret(atLine: shown(line))
            text.reveal(line: shown(line))
        case .top(let line, let fraction):
            text.restCaret(atLine: shown(line))
            isFollowingScroll = true
            text.scroll(toLine: line, fraction: fraction)
            isFollowingScroll = false
        }
    }

    /// Where the rendered view is, or is going, when it is all that shows.
    var markdownPlace: MarkdownPlace? {
        guard markdownMode == .rendered else { return nil }
        if let pendingMarkdownPlace { return pendingMarkdownPlace }
        return (markdownView?.textView.topLinePosition()).map { .top(line: $0.line, fraction: $0.fraction) }
    }

    /// A tab comes back (#120), shown as it was or, by now, the other way: then at the same line.
    func restoreMarkdown(_ page: MarkdownPlace?) {
        guard markdownMode == .rendered else {
            if markdownMode != nil, case .top(let line, let fraction)? = page { scrollCanvas(toLine: line, fraction: fraction) }
            return
        }
        guard let top = container?.canvas.topLinePosition() else { return }
        showInMarkdown(page ?? .top(line: top.line, fraction: top.fraction))
    }

    private func scrollCanvas(toLine line: Int, fraction: CGFloat) {
        guard let container else { return }
        let canvas = container.canvas
        let row = canvas.row(forLine: line, side: .right)
        let top = canvas.scrollY(forRow: row), next = canvas.scrollY(forRow: row + 1)
        container.scroll(toY: top + max(0, next - top) * fraction, animated: false)
    }

    private func canvasDidScroll() {
        guard markdownMode == .split, !isFollowingScroll, let text = markdownView?.textView, let canvas = container?.canvas else { return }
        let top = canvas.topLinePosition()
        isFollowingScroll = true
        text.scroll(toLine: top.line, fraction: top.fraction)
        isFollowingScroll = false
    }

    private func markdownDidScroll() {
        guard markdownMode == .split, !isFollowingScroll, let text = markdownView?.textView else { return }
        let top = text.topLinePosition()
        isFollowingScroll = true
        scrollCanvas(toLine: top.line, fraction: top.fraction)
        isFollowingScroll = false
    }
}
