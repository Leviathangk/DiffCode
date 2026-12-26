import AppKit

/// Lines of the document that differ from what they are compared with, for the bars beside the text.
struct MarkdownChange: Equatable {
    enum Kind { case added, modified, deleted }
    /// The lines changed; empty for lines taken out before `lines.lowerBound`.
    var lines: Range<Int>
    var kind: Kind
}

/// One change of the text made in the rendered view, for whoever keeps the file's text.
struct MarkdownEdit {
    /// What was replaced, in the text before the change, and what stands there now.
    var range: NSRange
    var replacement: String
    /// The selection before and after.
    var before: NSRange
    var after: NSRange
}

/// The layout manager hands the drawing around the text to the view. Drawing happens on the main thread, which
/// the text system does not say of itself.
final class MarkdownLayoutManager: NSLayoutManager {
    weak var owner: MarkdownTextView?

    override func drawBackground(forGlyphRange glyphsToShow: NSRange, at origin: NSPoint) {
        if let owner { MainActor.assumeIsolated { owner.drawBehindText(glyphs: glyphsToShow, origin: origin) } }
        super.drawBackground(forGlyphRange: glyphsToShow, at: origin)
    }

    override func drawGlyphs(forGlyphRange glyphsToShow: NSRange, at origin: NSPoint) {
        super.drawGlyphs(forGlyphRange: glyphsToShow, at: origin)
        if let owner { MainActor.assumeIsolated { owner.drawOverText(glyphs: glyphsToShow, origin: origin) } }
    }

    override func processEditing(for textStorage: NSTextStorage, edited editMask: NSTextStorageEditActions, range newCharRange: NSRange,
                                 changeInLength delta: Int, invalidatedRange invalidatedCharRange: NSRange) {
        guard let owner else {
            super.processEditing(for: textStorage, edited: editMask, range: newCharRange, changeInLength: delta, invalidatedRange: invalidatedCharRange)
            return
        }
        let selection = MainActor.assumeIsolated { owner.selectionAfterEdit() }
        super.processEditing(for: textStorage, edited: editMask, range: newCharRange, changeInLength: delta, invalidatedRange: invalidatedCharRange)
        if let selection { MainActor.assumeIsolated { owner.restoreSelection(selection) } }
    }
}

/// Markdown shown as it reads and edited in place. The text it holds is always the source: what is hidden is
/// only not drawn, so the file is never rewritten by showing it.
final class MarkdownTextView: NSTextView, @preconcurrency NSTextStorageDelegate, @preconcurrency NSLayoutManagerDelegate {
    private(set) var document = MarkdownDocument()
    private(set) var styler: MarkdownStyler?
    private(set) var looks: [MarkdownLineLook] = []
    /// What each line was drawn with shown as written.
    private var lineKeys: [[Int]] = []
    private var signatures: [Int] = []
    private(set) var reveal = MarkdownReveal()
    /// The caret was put somewhere, with the mouse or a key. Until then (a file just opened) nothing shows as it is
    /// written: the page is read first, and what happens to stand at its start does not open by itself.
    private var caretPlaced = false
    /// The match Find is at, while nothing is being edited here: it shows as the selection would, so a match in
    /// what is hidden (a link's address) opens the thing it is in.
    private var found: Range<Int>?
    private(set) var theme: MarkdownTheme
    private(set) var metrics: MarkdownMetrics
    let images = MarkdownImages()

    var changes: [MarkdownChange] = [] {
        didSet { if changes != oldValue { needsDisplay = true } }
    }

    /// Asked to make a change of the text its own. Returns false to refuse it; the text is then put back.
    var onEdit: ((MarkdownEdit) -> Bool)?
    /// A link was followed.
    var onOpenLink: ((String) -> Void)?
    /// The caret was moved or the selection changed, by the person and not by a change of the text.
    var onSelectionChange: (() -> Void)?
    /// Escape, with nothing of the view's own to close.
    var onExit: (() -> Void)?
    /// A key scrolled the page, one that cannot be typed in.
    var onScrollKey: (() -> Void)?
    /// The outline was asked for from the context menu.
    var onOutline: (() -> Void)?
    /// Export as HTML or as PDF was picked from the menu.
    var onExport: ((MarkdownExportFormat) -> Void)?
    /// Files that are none to put in the page are held over it, or no longer (`dropped` nil), or were let go there: they are the
    /// window's to take.
    var onFiles: ((_ over: Bool, _ dropped: [URL]?) -> Void)?
    /// Those being held over the page now.
    private var filesOver: [URL]?

    /// The text is being set from outside: not a change to report.
    private var isSyncing = false
    /// The characters the change being processed replaced: where the new ones are, and by how much the text grew.
    private var characterEdit: (range: NSRange, delta: Int)?
    /// The selection is being put where a change left it, which is no move of the caret.
    private var isRestoringSelection = false
    /// The part of the text changed since the last report: where it starts, and where it ended before and ends now.
    private var pending: (start: Int, oldEnd: Int, newEnd: Int)?
    private var textBeforeEdit = ""
    private var selectionBeforeEdit = NSRange(location: 0, length: 0)
    /// A command that moves to the start of the line is running: the caret stays on its line.
    private var staysOnLine = false
    private var isDragging = false

    private var storage: NSTextStorage { textStorage! }
    private var manager: NSLayoutManager { layoutManager! }

    // MARK: The table cell being edited (#42)

    /// The field the table cell being edited is typed in, over the cell; the cell (its table, row and column); and the
    /// part of the source the field holds: the cell's text, with any spaces typed at its ends that the cell leaves out.
    var cellEditor: MarkdownCellEditor?
    var editedCell: (table: Int, row: Int, column: Int)?
    var cellStart = 0
    var cellLength = 0
    /// The field's own change or selection is being copied into the page: the page's caret follows it.
    var isMirroringCell = false
    /// How the caret is moving with the keys, for one that moves into a table.
    var tableEntry: MarkdownTableEntry?

    /// An input method's composition is under way, on the page or in a table cell's field.
    var isComposing: Bool { hasMarkedText() || cellEditor?.hasMarkedText() == true }

    /// The keyboard is the page's, or the field's over a table cell on it.
    var hasKeyboard: Bool {
        guard let responder = window?.firstResponder else { return false }
        return responder === self || (cellEditor != nil && responder === cellEditor)
    }

    init(theme: MarkdownTheme, metrics: MarkdownMetrics) {
        self.theme = theme
        self.metrics = metrics
        let storage = NSTextStorage()
        let manager = MarkdownLayoutManager()
        let container = NSTextContainer(size: NSSize(width: 600, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = false
        container.lineFragmentPadding = 0
        manager.addTextContainer(container)
        manager.usesFontLeading = false
        manager.allowsNonContiguousLayout = false
        storage.addLayoutManager(manager)
        super.init(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: container)
        manager.owner = self
        manager.delegate = self
        storage.delegate = self
        images.onArrival = { [weak self] in self?.picturesArrived() }

        isRichText = false
        allowsUndo = false
        isAutomaticQuoteSubstitutionEnabled = false
        isAutomaticDashSubstitutionEnabled = false
        isAutomaticTextReplacementEnabled = false
        isAutomaticSpellingCorrectionEnabled = false
        isAutomaticLinkDetectionEnabled = false
        isAutomaticDataDetectionEnabled = false
        isContinuousSpellCheckingEnabled = false
        isGrammarCheckingEnabled = false
        smartInsertDeleteEnabled = false
        // What is on disk is what was typed: no suggestions to accept (Tab moves list items here), no rewriting.
        isAutomaticTextCompletionEnabled = false
        inlinePredictionType = .no
        if #available(macOS 15.0, *) {
            writingToolsBehavior = .none
            mathExpressionCompletionType = .no
        }
        usesFindBar = false
        isVerticallyResizable = true
        isHorizontallyResizable = false
        autoresizingMask = [.width]
        minSize = NSSize(width: 0, height: 0)
        maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        linkTextAttributes = [:]
        applyTheme()
        placeColumn()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    // MARK: Look

    func setLook(theme: MarkdownTheme, metrics: MarkdownMetrics) {
        let same = theme.revision == self.theme.revision && theme.isDark == self.theme.isDark && metrics == self.metrics
        guard !same else { return }
        self.theme = theme
        self.metrics = metrics
        applyTheme()
        placeColumn()
        restyleEverything()
    }

    private func applyTheme() {
        backgroundColor = theme.background
        drawsBackground = true
        insertionPointColor = theme.text
        selectedTextAttributes = [.backgroundColor: theme.selection]
        typingAttributes = [.font: metrics.body, .foregroundColor: theme.text]
        cellEditor?.setLook(text: theme.text, selection: theme.selection)
    }

    /// The room left of the text for the bars that mark changes, and at least this much on its right.
    static let margin: CGFloat = 28

    /// Puts the column of text in the middle of the view, no wider than reads well. SwiftUI takes all the room from a view
    /// while it puts it in its place: the text is not laid out for that.
    private func placeColumn() {
        guard let container = textContainer, bounds.width > 1 else { return }
        let column = max(120, min(metrics.maxWidth, bounds.width - Self.margin * 2))
        let inset = NSSize(width: max(Self.margin, ((bounds.width - column) / 2).rounded(.down)), height: 30)
        if textContainerInset != inset { textContainerInset = inset }
        if abs(container.size.width - column) > 0.5 {
            container.size = NSSize(width: column, height: CGFloat.greatestFiniteMagnitude)
            if styler?.setWidth(column) == true, let lines = styler?.widthDependent, !lines.isEmpty {
                restyle(lines.sorted())
            }
        }
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        placeColumn()
        if cellEditor != nil { positionCellEditor() }
    }

    override func viewWillDraw() {
        if cellEditor != nil { positionCellEditor() }
        super.viewWillDraw()
    }

    override var isEditable: Bool {
        didSet { if !isEditable, cellEditor != nil { closeCellEditor(focusPage: false) } }
    }

    // MARK: Text

    /// The source; where the page is only read, without what is too long for it (`excerpt`).
    var source: String { storage.string }

    /// What the text to come next leaves out: set just before that text, and never for a page that is typed in.
    var excerpt: MarkdownExcerpt? {
        didSet { images.data = excerpt?.data ?? [:] }
    }

    /// What is copied (or dragged out) is the file's text, also where the page holds less of it.
    override func writeSelection(to pasteboard: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard type == .string, let excerpt else { return super.writeSelection(to: pasteboard, type: type) }
        let page = storage.string as NSString
        return pasteboard.setString(selectedRanges.map { excerpt.whole($0.rangeValue, of: page) }.joined(separator: "\n"), forType: .string)
    }

    /// Shows a new document.
    /// - Parameter revision: the commit the document is the version of, whose pictures it shows; nil for the
    ///   working tree's.
    func setSource(_ string: String, base: URL?, root: URL?, revision: MarkdownImages.Revision? = nil) {
        if cellEditor != nil { closeCellEditor(focusPage: window?.firstResponder === cellEditor) }
        images.base = base
        images.root = root
        images.revision = revision
        pending = nil
        found = nil
        isSyncing = true
        // Nothing of the old text carries over: its looks are dropped before the layout hears of the new one.
        document = MarkdownDocument()
        looks = []
        lineKeys = []
        signatures = []
        styler = nil
        storage.replaceCharacters(in: NSRange(location: 0, length: storage.length), with: string)
        isSyncing = false
        setSelectedRange(NSRange(location: 0, length: 0))
        if caretPlaced {
            caretPlaced = false
            updateReveal()
            updateInsertionPointStateAndRestartTimer(false)
        }
    }

    /// Takes a text changed elsewhere (in the source view, on disk), keeping the caret and the scroll position
    /// where the text around them is unchanged.
    func syncSource(_ string: String) {
        let old = storage.string as NSString, new = string as NSString
        guard !old.isEqual(to: string) else { return }
        var prefix = 0
        let limit = min(old.length, new.length)
        while prefix < limit, old.character(at: prefix) == new.character(at: prefix) { prefix += 1 }
        var suffix = 0
        while suffix < limit - prefix, old.character(at: old.length - 1 - suffix) == new.character(at: new.length - 1 - suffix) { suffix += 1 }
        // Not in the middle of a pair of units that make one character.
        while prefix > 0, prefix < new.length, UTF16.isTrailSurrogate(new.character(at: prefix)) { prefix -= 1 }
        while suffix > 0, UTF16.isTrailSurrogate(new.character(at: new.length - suffix)) { suffix -= 1 }
        let replaced = NSRange(location: prefix, length: old.length - prefix - suffix)
        let replacement = new.substring(with: NSRange(location: prefix, length: new.length - prefix - suffix))
        let selection = selectedRange()
        pending = nil
        isSyncing = true
        storage.replaceCharacters(in: replaced, with: replacement)
        isSyncing = false
        // The selection stays with the text it was in.
        var location = selection.location, end = NSMaxRange(selection)
        let delta = (replacement as NSString).length - replaced.length
        func moved(_ offset: Int) -> Int {
            if offset <= replaced.location { return offset }
            if offset >= NSMaxRange(replaced) { return offset + delta }
            return min(offset, replaced.location + (replacement as NSString).length)
        }
        location = moved(location)
        end = max(location, moved(end))
        setSelectedRange(NSRange(location: min(location, storage.length), length: min(end, storage.length) - min(location, storage.length)))
        updateReveal()
    }

    // MARK: Reading and styling

    func textStorage(_ textStorage: NSTextStorage, willProcessEditing editedMask: NSTextStorageEditActions, range editedRange: NSRange,
                     changeInLength delta: Int) {
        guard editedMask.contains(.editedCharacters) else { return }
        if !isSyncing { extendPending(editedRange, delta: delta) }
        characterEdit = (editedRange, delta)
        read(edited: editedRange, delta: delta)
    }

    /// Where the selection belongs once the change being processed is made. The text system moves it to the end
    /// of everything the change touched, and that is every line styled anew: more than what was typed or deleted.
    fileprivate func selectionAfterEdit() -> NSRange? {
        guard let edit = characterEdit else { return nil }
        characterEdit = nil
        let selection = selectedRange()
        // Before the change it stays, after it it moves along, and touching it the caret goes behind the new text.
        if NSMaxRange(selection) < edit.range.location { return selection }
        if selection.location > NSMaxRange(edit.range) - edit.delta {
            return NSRange(location: selection.location + edit.delta, length: selection.length)
        }
        return NSRange(location: NSMaxRange(edit.range), length: 0)
    }

    fileprivate func restoreSelection(_ range: NSRange) {
        let length = storage.length
        let clamped = NSRange(location: min(range.location, length), length: min(range.length, length - min(range.location, length)))
        guard clamped != selectedRange() else { return }
        isRestoringSelection = true
        setSelectedRange(clamped)
        isRestoringSelection = false
    }

    private func extendPending(_ edited: NSRange, delta: Int) {
        // The end of what was replaced, counted in the text as it was before this change.
        let replacedEnd = NSMaxRange(edited) - delta
        if var pending {
            if replacedEnd > pending.newEnd {
                pending.oldEnd += replacedEnd - pending.newEnd
                pending.newEnd = replacedEnd
            }
            pending.start = min(pending.start, edited.location)
            pending.newEnd += delta
            self.pending = pending
        } else {
            pending = (edited.location, replacedEnd, NSMaxRange(edited))
        }
    }

    /// What a line's look depends on, with every place in it counted from the line's start: a line that only
    /// moved (something was typed above it) has the signature it had.
    private func signature(_ index: Int, of document: MarkdownDocument, spans: [Int]) -> Int {
        let line = document.lines[index]
        let start = line.range.lowerBound
        var hasher = Hasher()
        hasher.combine(line.range.count)
        hasher.combine(line.contentStart - start)
        hasher.combine(line.quoteDepth)
        hasher.combine(line.listDepth)
        Self.combine(line.kind, from: start, into: &hasher)
        for prefix in line.prefixes {
            hasher.combine(prefix.range.lowerBound - start)
            hasher.combine(prefix.range.count)
            if case .item(_, _, let ordered, let number, let task) = prefix {
                hasher.combine(ordered)
                hasher.combine(number)
                hasher.combine(task?.checked)
            }
        }
        for spanIndex in spans {
            let span = document.spans[spanIndex]
            hasher.combine(span.range.lowerBound - start)
            hasher.combine(span.range.count)
            hasher.combine(span.open.count)
            hasher.combine(span.close.count)
            hasher.combine(span.kind)
            hasher.combine(span.url)
        }
        // What is above decides the room between the two.
        if index > 0 {
            let above = document.lines[index - 1]
            Self.combine(above.kind, from: above.range.lowerBound, into: &hasher)
            hasher.combine(above.quoteDepth)
            hasher.combine(above.listDepth)
            hasher.combine(above.prefixes.count)
        }
        return hasher.finalize()
    }

    private static func combine(_ kind: MarkdownDocument.Kind, from start: Int, into hasher: inout Hasher) {
        switch kind {
        case .blank: hasher.combine(0)
        case .paragraph: hasher.combine(1)
        case .heading(let level, let marker, let closing):
            hasher.combine(2)
            hasher.combine(level)
            hasher.combine(marker.lowerBound - start)
            hasher.combine(marker.count)
            hasher.combine(closing.lowerBound - start)
            hasher.combine(closing.count)
        case .setextUnderline(let level):
            hasher.combine(3)
            hasher.combine(level)
        case .thematicBreak: hasher.combine(4)
        case .fenceOpen(let block):
            hasher.combine(5)
            hasher.combine(block)
        case .fenceClose(let block):
            hasher.combine(6)
            hasher.combine(block)
        case .code(let block):
            hasher.combine(7)
            hasher.combine(block)
        case .tableHeader(let table):
            hasher.combine(8)
            hasher.combine(table)
        case .tableDelimiter(let table):
            hasher.combine(9)
            hasher.combine(table)
        case .tableRow(let table, let row):
            hasher.combine(10)
            hasher.combine(table)
            hasher.combine(row)
        case .html(let number):
            hasher.combine(11)
            hasher.combine(number)
        case .definition: hasher.combine(12)
        case .footnote(let marker):
            hasher.combine(13)
            hasher.combine(marker.lowerBound - start)
            hasher.combine(marker.count)
        }
    }

    /// Reads the text again after a change of its characters and restyles the lines the change reaches.
    private func read(edited: NSRange, delta: Int) {
        let string = storage.string
        let units = Array(string.utf16)
        let oldCount = document.lines.count
        let oldSignatures = signatures
        let oldWidthDependent = self.styler?.widthDependent ?? []
        document = MarkdownDocument.parse(units)
        let styler = MarkdownStyler(doc: document, text: string as NSString, theme: theme, metrics: metrics, images: images,
                                    width: textContainer?.size.width ?? 600)
        self.styler = styler
        let count = document.lines.count
        signatures = (0..<count).map { signature($0, of: document, spans: styler.spansByLine[$0]) }

        // The lines before and after the change that read as they did keep their attributes.
        var first = count == 0 ? 0 : document.lineIndex(at: edited.location)
        var last = count == 0 ? -1 : document.lineIndex(at: NSMaxRange(edited))
        var keepBefore = 0
        while keepBefore < first, keepBefore < oldCount, oldSignatures[keepBefore] == signatures[keepBefore] { keepBefore += 1 }
        var keepAfter = 0
        while keepAfter < count - 1 - last, keepAfter < oldCount - keepBefore,
              oldSignatures[oldCount - 1 - keepAfter] == signatures[count - 1 - keepAfter] { keepAfter += 1 }
        first = min(first, keepBefore)
        last = max(last, count - 1 - keepAfter)
        // A block is styled as a whole: its colours, its columns and its tags run through all its lines.
        if count > 0 {
            if let block = styler.blockLines(at: min(first, count - 1)) { first = min(first, block.lowerBound) }
            if let block = styler.blockLines(at: min(max(last, 0), count - 1)) { last = max(last, block.upperBound - 1) }
        }
        let kept = (before: min(first, oldCount), after: max(0, min(count - 1 - last, oldCount - min(first, oldCount))))
        // Pictures and tables on the lines kept are still laid out to the width when it changes.
        styler.carryWidthDependent(oldWidthDependent.compactMap { line -> Int? in
            if line < kept.before { return line }
            if line >= oldCount - kept.after, line < oldCount { return line + count - oldCount }
            return nil
        })
        // The caret will most likely stand after what was typed.
        let caret = NSMaxRange(edited)
        var predicted = shouldReveal && tableIndex(at: caret) == nil ? MarkdownReveal(selection: caret..<caret) : MarkdownReveal()
        predicted.cell = editedRevealCell()
        var newLooks = Array(looks.prefix(kept.before))
        var newKeys = Array(lineKeys.prefix(kept.before))
        newLooks.reserveCapacity(count)
        if first <= last {
            for index in first...last {
                newLooks.append(styler.style(index, in: storage, reveal: predicted))
                newKeys.append(styler.revealKey(index, predicted))
            }
        }
        if kept.after > 0 {
            newLooks.append(contentsOf: looks.suffix(kept.after))
            newKeys.append(contentsOf: lineKeys.suffix(kept.after))
        }
        looks = newLooks
        lineKeys = newKeys
        reveal = predicted
        decorateMarkedText()
    }

    /// Styles lines again, the text being the same.
    private func restyle(_ lines: [Int]) {
        guard let styler, !lines.isEmpty else { return }
        storage.beginEditing()
        for index in lines where index < looks.count {
            looks[index] = styler.style(index, in: storage, reveal: reveal)
            lineKeys[index] = styler.revealKey(index, reveal)
        }
        decorateMarkedText()
        storage.endEditing()
        // The glyphs depend on attributes the layout does not know of.
        for index in lines where index < document.lines.count {
            let line = document.lines[index]
            let range = NSRange(location: line.range.lowerBound, length: min(storage.length, line.range.upperBound + 1) - line.range.lowerBound)
            manager.invalidateGlyphs(forCharacterRange: range, changeInLength: 0, actualCharacterRange: nil)
            manager.invalidateLayout(forCharacterRange: range, actualCharacterRange: nil)
        }
        needsDisplay = true
        if cellEditor != nil { loadCellEditor(selection: nil) }
    }

    /// The commit whose pictures show, for the same file shown as another commit's version.
    func setPictureRevision(_ revision: MarkdownImages.Revision?) {
        guard images.revision != revision else { return }
        images.revision = revision
        restyleEverything()
    }

    /// Whether pictures on the web are fetched (a setting).
    var fetchesWebPictures: Bool {
        get { images.fetchesWeb }
        set {
            guard images.fetchesWeb != newValue else { return }
            images.fetchesWeb = newValue
            restyleEverything()
        }
    }

    private var restyleForPictures = false

    /// Pictures read in the background take their room once they arrive: those that come together, in one go.
    private func picturesArrived() {
        guard !restyleForPictures else { return }
        restyleForPictures = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.restyleForPictures = false
            self.restyleEverything()
        }
    }

    private func restyleEverything() {
        guard storage.length > 0 || !document.lines.isEmpty else { return }
        styler = MarkdownStyler(doc: document, text: storage.string as NSString, theme: theme, metrics: metrics, images: images,
                                width: textContainer?.size.width ?? 600)
        restyle(Array(document.lines.indices))
    }

    /// An input method's composition keeps the underline that marks it.
    private func decorateMarkedText() {
        guard hasMarkedText() else { return }
        let marked = markedRange()
        guard marked.location != NSNotFound, marked.length > 0, NSMaxRange(marked) <= storage.length else { return }
        storage.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: marked)
    }

    override func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange)
        decorateMarkedText()
    }

    // MARK: What is shown as written

    /// Markers show only while the text is being edited here.
    private var shouldReveal: Bool { isEditable && caretPlaced && window?.firstResponder === self }

    func updateReveal() {
        // Not while the button is down: the text would move under the pointer, and letting go would select what
        // moved there. Becoming first responder asks for this from the queue, which runs during the click.
        guard let styler, !isDragging else { return }
        var next = MarkdownReveal()
        if shouldReveal {
            let selection = selectedRange()
            // The caret in a table goes into the field over its cell: the table stays drawn (#42).
            if !(selection.length == 0 && tableIndex(at: selection.location) != nil) {
                next.selection = selection.location..<NSMaxRange(selection)
            }
        } else if let found {
            next.selection = found
        }
        next.cell = editedRevealCell()
        var candidates = Set(lineKeys.indices.filter { !lineKeys[$0].isEmpty })
        if let shown = styler.linesShown(by: next) { candidates.formUnion(shown) }
        if let cell = next.cell, document.tables.indices.contains(cell.table) { candidates.formUnion(document.tables[cell.table].lines) }
        let changed = candidates.filter { $0 < lineKeys.count && styler.revealKey($0, next) != lineKeys[$0] }
        reveal = next
        // A block opens and closes as a whole.
        var lines = Set(changed)
        for index in changed {
            if let block = styler.blockLines(at: index) { lines.formUnion(block) }
        }
        restyle(lines.sorted())
    }

    override func becomeFirstResponder() -> Bool {
        let result = super.becomeFirstResponder()
        if result {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.updateReveal()
                // The keyboard came back to the page with its caret in a table (from the find bar, say): the cell opens.
                let selection = self.selectedRange()
                if self.cellEditor == nil, !self.isDragging, self.caretPlaced, self.isEditable, self.window?.firstResponder === self,
                   selection.length == 0, let table = self.tableIndex(at: selection.location) {
                    self.enterTable(table, at: selection.location, entry: nil)
                }
            }
        }
        return result
    }

    override func resignFirstResponder() -> Bool {
        let result = super.resignFirstResponder()
        if result { DispatchQueue.main.async { [weak self] in self?.updateReveal() } }
        return result
    }

    // MARK: The selection

    /// Where line `index` starts for the caret: after the markers that stand before its text.
    private func contentStart(_ index: Int) -> Int { document.lines[index].textStart }

    override func setSelectedRanges(_ ranges: [NSValue], affinity: NSSelectionAffinity, stillSelecting: Bool) {
        var ranges = ranges
        if isRestoringSelection {
            super.setSelectedRanges(ranges, affinity: affinity, stillSelecting: stillSelecting)
            return
        }
        if ranges.count == 1, !document.lines.isEmpty, !isSyncing {
            let old = selectedRange()
            let wanted = ranges[0].rangeValue
            let snapped = snap(wanted, from: old, byKeyboard: !stillSelecting && !isDragging)
            if snapped != wanted { ranges = [NSValue(range: snapped)] }
        }
        let before = selectedRange()
        super.setSelectedRanges(ranges, affinity: affinity, stillSelecting: stillSelecting)
        if !isSyncing, !caretPlaced {
            caretPlaced = true
            showInsertionIndicator()
            updateInsertionPointStateAndRestartTimer(true)
        }
        if !stillSelecting, !isSyncing, !isDragging { updateReveal() }
        if !stillSelecting, !isSyncing, pending == nil, selectedRange() != before { onSelectionChange?() }
        if !stillSelecting, !isSyncing, !isDragging, !isRestoringSelection, !isMirroringCell { caretMovedForTables() }
    }

    /// The page's caret moved by itself (not as the field over a cell moved it): with a cell open, the field follows
    /// it; otherwise a caret that the keys put in a table opens the cell there (#42).
    private func caretMovedForTables() {
        if cellEditor != nil {
            followPageCaret()
            return
        }
        let selection = selectedRange()
        guard isEditable, window?.firstResponder === self, selection.length == 0, let table = tableIndex(at: selection.location) else { return }
        let entry = tableEntry
        // After the key's own work is done.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.cellEditor == nil, self.window?.firstResponder === self, self.selectedRange() == selection else { return }
            self.enterTable(table, at: selection.location, entry: entry)
        }
    }

    /// Where the caret stands across, in the view.
    private func caretX() -> CGFloat {
        guard let container = textContainer else { return 0 }
        let glyphs = manager.glyphRange(forCharacterRange: NSRange(location: min(selectedRange().location, storage.length), length: 0),
                                        actualCharacterRange: nil)
        return manager.boundingRect(forGlyphRange: glyphs, in: container).minX + textContainerOrigin.x
    }

    /// Keeps the caret out of the markers before a line's text, which are not shown.
    private func snap(_ range: NSRange, from old: NSRange, byKeyboard: Bool) -> NSRange {
        let length = storage.length
        guard range.location <= length, NSMaxRange(range) <= length else { return range }
        // On a formula or a diagram: into its source, which then shows (#42). Coming from before it, the start of
        // the source; from after it, or clicked, the end.
        if range.length == 0, let source = figureSource(at: range.location) {
            // Already in that block, as an edit in its source leaves the caret while the block is drawn again for a
            // moment: left where it is, or Return there would send it to the end of the source.
            if old.location <= length, let lines = drawnLines(document.lineIndex(at: range.location)),
               lines.contains(document.lineIndex(at: old.location)) {
                return range
            }
            let forward = byKeyboard && old.length == 0 && old.location < range.location
            return NSRange(location: forward ? source.lowerBound : source.upperBound, length: 0)
        }
        if range.length == 0 {
            let index = document.lineIndex(at: range.location)
            let start = document.lines[index].range.lowerBound, content = contentStart(index)
            guard range.location >= start, range.location < content else { return range }
            // Leftwards from the start of the text is the end of the line above.
            if byKeyboard, !staysOnLine, old.length == 0, old.location == content, start > 0 {
                return NSRange(location: start - 1, length: 0)
            }
            return NSRange(location: content, length: 0)
        }
        var lower = range.location, upper = NSMaxRange(range)
        func moved(_ offset: Int, from before: Int) -> Int {
            let index = document.lineIndex(at: offset)
            let start = document.lines[index].range.lowerBound, content = contentStart(index)
            guard offset > start, offset < content else { return offset }
            if byKeyboard, !staysOnLine, offset < before, before == content { return max(0, start - 1) }
            return content
        }
        if lower != old.location { lower = moved(lower, from: old.location) }
        if upper != NSMaxRange(old) { upper = moved(upper, from: NSMaxRange(old)) }
        if upper < lower { upper = lower }
        return NSRange(location: lower, length: upper - lower)
    }

    override func moveToBeginningOfLine(_ sender: Any?) { onLine { super.moveToBeginningOfLine(sender) } }
    override func moveToLeftEndOfLine(_ sender: Any?) { onLine { super.moveToLeftEndOfLine(sender) } }
    override func moveToBeginningOfLineAndModifySelection(_ sender: Any?) { onLine { super.moveToBeginningOfLineAndModifySelection(sender) } }
    override func moveToLeftEndOfLineAndModifySelection(_ sender: Any?) { onLine { super.moveToLeftEndOfLineAndModifySelection(sender) } }
    override func moveToBeginningOfParagraph(_ sender: Any?) { onLine { super.moveToBeginningOfParagraph(sender) } }
    override func moveUp(_ sender: Any?) { entering(.vertical(down: false, x: caretX())) { onLine { super.moveUp(sender) } } }
    override func moveDown(_ sender: Any?) { entering(.vertical(down: true, x: caretX())) { onLine { super.moveDown(sender) } } }
    override func moveLeft(_ sender: Any?) { entering(.sideways(forward: false)) { super.moveLeft(sender) } }
    override func moveRight(_ sender: Any?) { entering(.sideways(forward: true)) { super.moveRight(sender) } }

    private func entering(_ entry: MarkdownTableEntry, _ body: () -> Void) {
        tableEntry = entry
        body()
        tableEntry = nil
    }

    private func onLine(_ body: () -> Void) {
        staysOnLine = true
        body()
        staysOnLine = false
    }

    override func mouseDown(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if handleClick(at: point, event: event) { return }
        // What the drag passes over stays as it is drawn until the button is let go.
        isDragging = true
        super.mouseDown(with: event)
        isDragging = false
        updateReveal()
        onSelectionChange?()
    }

    // MARK: Changes of the text

    override func shouldChangeText(in affectedCharRange: NSRange, replacementString: String?) -> Bool {
        guard super.shouldChangeText(in: affectedCharRange, replacementString: replacementString) else { return false }
        if pending == nil {
            textBeforeEdit = storage.string
            selectionBeforeEdit = selectedRange()
        }
        return true
    }

    override func didChangeText() {
        super.didChangeText()
        report()
        updateReveal()
    }

    /// Hands what was typed to whoever keeps the file's text. A composition is not text yet.
    private func report() {
        guard !hasMarkedText(), let pending else { return }
        self.pending = nil
        let old = textBeforeEdit as NSString, new = storage.string as NSString
        guard pending.oldEnd <= old.length, pending.newEnd <= new.length, pending.start <= pending.oldEnd, pending.start <= pending.newEnd else { return }
        // Only what really differs: a composition types and takes back more than it leaves.
        var start = pending.start, oldEnd = pending.oldEnd, newEnd = pending.newEnd
        while start < oldEnd, start < newEnd, old.character(at: start) == new.character(at: start) { start += 1 }
        while oldEnd > start, newEnd > start, old.character(at: oldEnd - 1) == new.character(at: newEnd - 1) {
            oldEnd -= 1
            newEnd -= 1
        }
        while start > 0, start < new.length, UTF16.isTrailSurrogate(new.character(at: start)) { start -= 1 }
        while oldEnd < old.length, UTF16.isTrailSurrogate(old.character(at: oldEnd)) {
            oldEnd += 1
            newEnd += 1
        }
        guard oldEnd > start || newEnd > start else { return }
        let edit = MarkdownEdit(range: NSRange(location: start, length: oldEnd - start),
                                replacement: new.substring(with: NSRange(location: start, length: min(new.length, newEnd) - start)),
                                before: selectionBeforeEdit, after: selectedRange())
        if let onEdit, !onEdit(edit) {
            // Refused (the file cannot be changed): the text goes back to what it was.
            syncSource(textBeforeEdit)
        }
    }

    /// Ends an input method's composition, keeping what it shows as text that was typed.
    func commitComposition() {
        cellEditor?.commitComposition()
        guard hasMarkedText() else { return }
        inputContext?.discardMarkedText()
        unmarkText()
        report()
    }

    /// Replaces a part of the text as if it had been typed.
    func replace(_ range: NSRange, with string: String, select selection: NSRange? = nil) {
        guard isEditable, shouldChangeText(in: range, replacementString: string) else { return }
        storage.replaceCharacters(in: range, with: string)
        if let selection { setSelectedRange(selection) }
        didChangeText()
    }

    // MARK: Keys

    override func insertNewline(_ sender: Any?) {
        if !breakLine(staying: false) { super.insertNewline(sender) }
    }

    /// ⇧↩ carries on the list or quote even from an empty line; it never types the line separator character.
    override func insertLineBreak(_ sender: Any?) {
        if !breakLine(staying: true) { super.insertNewline(sender) }
    }

    override func insertNewlineIgnoringFieldEditor(_ sender: Any?) { insertNewline(sender) }

    override func deleteBackward(_ sender: Any?) {
        if !deleteMarker() { super.deleteBackward(sender) }
    }

    override func insertTab(_ sender: Any?) {
        if !shiftLines(outwards: false) { super.insertTab(sender) }
    }

    override func insertBacktab(_ sender: Any?) {
        _ = shiftLines(outwards: true)
    }

    override func insertText(_ string: Any, replacementRange: NSRange) {
        if replacementRange.location == NSNotFound, let typed = string as? String, wrapSelection(typing: typed) { return }
        super.insertText(string, replacementRange: replacementRange)
    }

    override func paste(_ sender: Any?) {
        if insertPictures(from: .general) { return }
        if !pasteLink() { pasteAsPlainText(sender) }
    }

    /// The files being dragged, when the page has no use for them. A text view would type their paths; pictures go into the page
    /// (`insertPictures`), and rows of the window's own lists are left as they are.
    private func filesForWindow(_ sender: NSDraggingInfo) -> [URL]? {
        guard onFiles != nil, RowDrag.current == nil,
              let files = sender.draggingPasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
              !files.isEmpty, !isEditable || !files.allSatisfy(MarkdownAssets.isPicture) else { return nil }
        return files
    }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        filesOver = filesForWindow(sender)
        guard filesOver != nil else { return super.draggingEntered(sender) }
        onFiles?(true, nil)
        return .copy
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        filesOver != nil ? .copy : super.draggingUpdated(sender)
    }

    override func draggingExited(_ sender: NSDraggingInfo?) {
        guard filesOver != nil else { return super.draggingExited(sender) }
        filesOver = nil
        onFiles?(false, nil)
    }

    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        filesOver != nil || super.prepareForDragOperation(sender)
    }

    override func concludeDragOperation(_ sender: NSDraggingInfo?) {
        guard filesOver != nil else { return super.concludeDragOperation(sender) }
        filesOver = nil
    }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        if let filesOver {
            onFiles?(false, filesOver)
            return true
        }
        let index = characterIndexForInsertion(at: convert(sender.draggingLocation, from: nil))
        if insertPictures(from: sender.draggingPasteboard, at: index) {
            window?.makeFirstResponder(self)
            return true
        }
        return super.performDragOperation(sender)
    }

    override func cancelOperation(_ sender: Any?) {
        if hasMarkedText() { super.cancelOperation(sender) } else { onExit?() }
    }

    override func keyDown(with event: NSEvent) {
        super.keyDown(with: event)
        if !isEditable, CodeCanvasView.scrollKeys.contains(event.keyCode) { onScrollKey?() }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if isEditable, window?.firstResponder === self, event.type == .keyDown {
            let flags = event.modifierFlags.intersection([.command, .shift, .option, .control])
            let key = event.charactersIgnoringModifiers?.lowercased()
            if flags == .command, key == "b" { toggle(.strong, marker: "**"); return true }
            if flags == .command, key == "i" { toggle(.emphasis, marker: "*"); return true }
        }
        return super.performKeyEquivalent(with: event)
    }

    // MARK: Layout

    func layoutManager(_ layoutManager: NSLayoutManager, shouldGenerateGlyphs glyphs: UnsafePointer<CGGlyph>,
                       properties: UnsafePointer<NSLayoutManager.GlyphProperty>, characterIndexes: UnsafePointer<Int>, font: NSFont,
                       forGlyphRange glyphRange: NSRange) -> Int {
        let storage = self.storage
        let count = glyphRange.length
        var changed: [NSLayoutManager.GlyphProperty]?
        var hiddenUntil = 0, hiddenValue = false
        var boxUntil = 0, boxValue = false
        for position in 0..<count {
            let index = characterIndexes[position]
            guard index < storage.length else { continue }
            if index >= hiddenUntil || index < hiddenUntil - 4096 {
                var range = NSRange()
                hiddenValue = storage.attribute(.markdownHidden, at: index, effectiveRange: &range) != nil
                hiddenUntil = NSMaxRange(range)
            }
            if index >= boxUntil || index < boxUntil - 4096 {
                var range = NSRange()
                boxValue = storage.attribute(.markdownBox, at: index, effectiveRange: &range) != nil
                boxUntil = NSMaxRange(range)
            }
            guard hiddenValue || boxValue else { continue }
            if changed == nil { changed = Array(UnsafeBufferPointer(start: properties, count: count)) }
            changed![position] = boxValue ? .controlCharacter : .null
        }
        guard let changed else { return 0 }
        changed.withUnsafeBufferPointer { buffer in
            layoutManager.setGlyphs(glyphs, properties: buffer.baseAddress!, characterIndexes: characterIndexes, font: font, forGlyphRange: glyphRange)
        }
        return count
    }

    func layoutManager(_ layoutManager: NSLayoutManager, shouldUse action: NSLayoutManager.ControlCharacterAction,
                       forControlCharacterAt charIndex: Int) -> NSLayoutManager.ControlCharacterAction {
        guard charIndex < storage.length else { return action }
        if storage.attribute(.markdownBox, at: charIndex, effectiveRange: nil) != nil { return .whitespace }
        if storage.attribute(.markdownJoin, at: charIndex, effectiveRange: nil) != nil { return .whitespace }
        return action
    }

    func layoutManager(_ layoutManager: NSLayoutManager, boundingBoxForControlGlyphAt glyphIndex: Int, for textContainer: NSTextContainer,
                       proposedLineFragment proposedRect: NSRect, glyphPosition: NSPoint, characterIndex charIndex: Int) -> NSRect {
        var width: CGFloat = 0
        if charIndex < storage.length {
            if let box = storage.attribute(.markdownBox, at: charIndex, effectiveRange: nil) as? MarkdownBox {
                width = box.size.width
            } else if storage.attribute(.markdownJoin, at: charIndex, effectiveRange: nil) != nil {
                width = (metrics.base * 0.3).rounded()
            }
        }
        return NSRect(x: glyphPosition.x, y: glyphPosition.y, width: width, height: 1)
    }

    func layoutManager(_ layoutManager: NSLayoutManager, shouldSetLineFragmentRect lineFragmentRect: UnsafeMutablePointer<NSRect>,
                       lineFragmentUsedRect: UnsafeMutablePointer<NSRect>, baselineOffset: UnsafeMutablePointer<CGFloat>,
                       in textContainer: NSTextContainer, forGlyphRange glyphRange: NSRange) -> Bool {
        let storage = self.storage
        let characters = layoutManager.characterRange(forGlyphRange: glyphRange, actualGlyphRange: nil)
        guard !document.lines.isEmpty, characters.location < storage.length else { return false }
        let first = document.lineIndex(at: characters.location)
        guard first < looks.count else { return false }
        let look = looks[first]
        var height = look.height, baseline = look.baseline
        // Something taller than the text stands in this fragment.
        storage.enumerateAttribute(.markdownBox, in: NSIntersectionRange(characters, NSRange(location: 0, length: storage.length))) { value, _, _ in
            guard let box = value as? MarkdownBox, box.size.height > 0 else { return }
            let rise = box.size.height - box.descent + 3
            if rise > baseline {
                height += rise - baseline
                baseline = rise
            }
            let fall = box.descent + 3
            if fall > height - baseline { height = baseline + fall }
        }
        if characters.location == document.lines[first].range.lowerBound {
            height += look.spaceBefore + look.gapBefore
            baseline += look.spaceBefore + look.gapBefore
        }
        let last = document.lineIndex(at: max(characters.location, NSMaxRange(characters) - 1))
        if last < looks.count, NSMaxRange(characters) >= min(document.lines[last].range.upperBound + 1, storage.length) {
            height += looks[last].spaceAfter
        }
        lineFragmentRect.pointee.size.height = height
        lineFragmentUsedRect.pointee.size.height = height
        baselineOffset.pointee = baseline
        // Code a row starts with keeps its background in the column: the row starts that much further in.
        if startsWithCode(characters) {
            lineFragmentRect.pointee.origin.x += Self.chipPadding
            lineFragmentRect.pointee.size.width -= Self.chipPadding
            lineFragmentUsedRect.pointee.origin.x += Self.chipPadding
        }
        return true
    }

    /// How far the background of code reaches past its text, on either side.
    static let chipPadding: CGFloat = 4

    /// Whether the first thing shown of these characters is code in a line set from the left.
    private func startsWithCode(_ characters: NSRange) -> Bool {
        let storage = self.storage
        let end = min(NSMaxRange(characters), storage.length)
        var index = characters.location
        while index < end {
            var hidden = NSRange()
            guard storage.attribute(.markdownHidden, at: index, longestEffectiveRange: &hidden, in: NSRange(location: index, length: end - index)) != nil else { break }
            index = NSMaxRange(hidden)
        }
        guard index < end, storage.attribute(.markdownChip, at: index, effectiveRange: nil) != nil else { return false }
        guard let style = storage.attribute(.paragraphStyle, at: index, effectiveRange: nil) as? NSParagraphStyle else { return true }
        return style.alignment == .left || style.alignment == .natural
    }

    // MARK: Geometry

    /// The rectangle of line `index` in the text container: from its first line fragment to its last.
    func lineRect(_ index: Int) -> NSRect? {
        guard index < document.lines.count else { return nil }
        let line = document.lines[index]
        let length = storage.length
        if line.range.lowerBound >= length {
            let extra = manager.extraLineFragmentRect
            return extra.height > 0 ? extra : nil
        }
        let first = manager.glyphIndexForCharacter(at: line.range.lowerBound)
        var rect = manager.lineFragmentRect(forGlyphAt: first, effectiveRange: nil)
        let end = min(line.range.upperBound, length - 1)
        if end > line.range.lowerBound {
            rect = rect.union(manager.lineFragmentRect(forGlyphAt: manager.glyphIndexForCharacter(at: end), effectiveRange: nil))
        }
        return rect
    }

    /// Where a line shows, for the marks of what changed: a line of a table drawn as one is its row there (the
    /// delimiter line, `| --- |`, the header's), since the table's own lines take no room.
    func markRect(_ index: Int) -> NSRect? {
        // A line of a formula or a diagram drawn in place of its block is the figure (#42).
        if let lines = drawnLines(index) { return lineRect(lines.lowerBound) }
        guard let table = document.tables.firstIndex(where: { $0.lines.contains(index) }) else { return lineRect(index) }
        let lines = document.tables[table].lines
        let header = document.lines[lines.lowerBound].range
        let length = storage.length
        guard header.lowerBound < length else { return lineRect(index) }
        var drawn: (box: MarkdownBox, at: Int)?
        storage.enumerateAttribute(.markdownBox, in: NSRange(location: header.lowerBound, length: min(header.upperBound, length) - header.lowerBound)) { value, range, stop in
            if let box = value as? MarkdownBox, box.content == .table(table) {
                drawn = (box, range.location)
                stop.pointee = true
            }
        }
        // Not drawn as a table (the caret is in it): its lines show as written.
        guard let drawn, let layout = styler?.layout(ofTable: table, reveal: reveal) else { return lineRect(index) }
        let frame = boxRect(drawn.box, at: drawn.at)
        let row = max(0, index - lines.lowerBound - 1)
        guard layout.rows.indices.contains(row) else { return frame }
        let top = layout.rows[..<row].reduce(0, +)
        return NSRect(x: frame.minX, y: frame.minY + top, width: frame.width, height: layout.rows[row])
    }

    /// The rectangle of a box in the text container.
    func boxRect(_ box: MarkdownBox, at character: Int) -> NSRect {
        let glyph = manager.glyphIndexForCharacter(at: character)
        let fragment = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
        let location = manager.location(forGlyphAt: glyph)
        return NSRect(x: fragment.minX + location.x, y: fragment.minY + location.y - box.size.height + box.descent,
                      width: box.size.width, height: box.size.height)
    }

    private var columnWidth: CGFloat { textContainer?.size.width ?? 0 }

    /// The panel a line is in, in the text container: the background of its whole block.
    private func panelRect(at index: Int) -> NSRect? {
        guard let styler, let block = styler.blockLines(at: index), let top = lineRect(block.lowerBound),
              let bottom = lineRect(block.upperBound - 1) else { return nil }
        let x = looks[index].panelX
        let gap = looks[block.lowerBound].gapBefore
        // A preview under the source is not in its panel.
        let preview = block.upperBound - 1 < looks.count ? looks[block.upperBound - 1].previewRoom : 0
        return NSRect(x: x, y: top.minY + gap, width: columnWidth - x, height: bottom.maxY - top.minY - gap - preview)
    }

    /// The lines of the block of code line `index` is in, when a formula or a diagram is drawn in its place (#42):
    /// its first line holds the figure.
    func drawnLines(_ index: Int) -> Range<Int>? {
        guard index < document.lines.count else { return nil }
        switch document.lines[index].kind {
        case .fenceOpen(let block), .code(let block), .fenceClose(let block):
            let lines = document.codeBlocks[block].lines
            let open = document.lines[lines.lowerBound].range
            guard open.lowerBound < storage.length,
                  (storage.attribute(.markdownBox, at: open.lowerBound, effectiveRange: nil) as? MarkdownBox)?.isBlockFigure == true else { return nil }
            return lines
        default:
            return nil
        }
    }

    /// Where the formula or the diagram typed above line `index` is drawn under it (#42), in the text container.
    func previewRect(_ index: Int) -> NSRect? {
        guard index < looks.count, let preview = looks[index].preview, let rect = lineRect(index) else { return nil }
        let look = looks[index]
        return NSRect(x: look.indent, y: rect.maxY - look.previewRoom + MarkdownLineLook.previewGap, width: preview.size.width, height: preview.size.height)
    }

    /// The source of a formula or a diagram drawn in place of its block (#42) that `offset` is on: from the start of
    /// its first line between the fences to the end of its last (the end of the opening fence when it has none).
    func figureSource(at offset: Int) -> Range<Int>? {
        guard !document.lines.isEmpty, offset <= storage.length, let lines = drawnLines(document.lineIndex(at: offset)),
              case .fenceOpen(let block) = document.lines[lines.lowerBound].kind else { return nil }
        let open = document.lines[lines.lowerBound].range
        let source = lines.filter { $0 < document.lines.count && document.lines[$0].kind == .code(block) }
        guard let first = source.first, let last = source.last else { return open.upperBound..<open.upperBound }
        let start = document.lines[first]
        return min(start.contentStart, start.range.upperBound)..<document.lines[last].range.upperBound
    }

    private func visibleLines(glyphs: NSRange) -> ClosedRange<Int>? {
        guard !document.lines.isEmpty, !looks.isEmpty else { return nil }
        let characters = manager.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        let first = document.lineIndex(at: characters.location)
        let last = min(looks.count - 1, document.lineIndex(at: NSMaxRange(characters)))
        return first <= last ? first...last : nil
    }

    // MARK: Drawing

    fileprivate func drawBehindText(glyphs: NSRange, origin: NSPoint) {
        guard let lines = visibleLines(glyphs: glyphs) else { return }
        var drawnPanels: [MarkdownLineLook.Panel] = []
        for index in lines {
            let look = looks[index]
            if let panel = look.panel, !drawnPanels.contains(panel), let rect = panelRect(at: index) {
                drawnPanels.append(panel)
                theme.codeBackground.setFill()
                NSBezierPath(roundedRect: rect.offsetBy(dx: origin.x, dy: origin.y), xRadius: 7, yRadius: 7).fill()
            }
            guard !look.quoteBars.isEmpty || look.rule || look.underline, let rect = lineRect(index) else { continue }
            for (order, bar) in look.quoteBars.enumerated() {
                // A bar that starts with this line starts under the room above it.
                let gap = order < look.quoteBarsAbove ? 0 : look.gapBefore
                theme.quoteBar.setFill()
                NSRect(x: origin.x + bar, y: origin.y + rect.minY + gap, width: 3, height: rect.height - gap).fill(using: .sourceOver)
            }
            if look.rule {
                theme.hairline.setFill()
                NSBezierPath(roundedRect: NSRect(x: origin.x + look.indent, y: origin.y + rect.midY - 1, width: columnWidth - look.indent, height: 2),
                             xRadius: 1, yRadius: 1).fill()
            }
            if look.underline, !look.collapsed {
                theme.hairline.setFill()
                let y = rect.maxY - look.spaceAfter + (metrics.base * 0.2).rounded()
                NSRect(x: origin.x + look.indent, y: origin.y + y, width: columnWidth - look.indent, height: 1).fill(using: .sourceOver)
            }
        }
        drawChips(glyphs: glyphs, origin: origin)
    }

    /// The bars that mark changes stand in the margin, left of the text container, where what the layout manager
    /// draws is cut off: they are drawn with the view's background.
    override func drawBackground(in rect: NSRect) {
        super.drawBackground(in: rect)
        guard !changes.isEmpty, let container = textContainer else { return }
        let origin = textContainerOrigin
        let inContainer = NSRect(x: 0, y: rect.minY - origin.y, width: container.size.width, height: rect.height)
        let glyphs = manager.glyphRange(forBoundingRect: inContainer, in: container)
        guard let lines = visibleLines(glyphs: glyphs) else { return }
        drawChanges(withWholeTables(lines), origin: origin)
    }

    /// The lines with every table any of them is in: as far as the text goes, the rows of a table drawn as one are
    /// all on its header line, so an area beside one row finds only that line.
    private func withWholeTables(_ lines: ClosedRange<Int>) -> ClosedRange<Int> {
        var first = lines.lowerBound, last = lines.upperBound
        for table in document.tables where table.lines.lowerBound <= last && table.lines.upperBound > first {
            first = min(first, table.lines.lowerBound)
            last = max(last, table.lines.upperBound - 1)
        }
        return first...last
    }

    /// The rounded backgrounds behind code in a line.
    private func drawChips(glyphs: NSRange, origin: NSPoint) {
        guard let container = textContainer else { return }
        let characters = manager.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        storage.enumerateAttribute(.markdownChip, in: characters) { value, range, _ in
            guard value != nil else { return }
            let font = storage.attribute(.font, at: range.location, effectiveRange: nil) as? NSFont ?? metrics.mono
            let run = manager.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
            // One background for each line the code is on.
            var glyph = run.location
            while glyph < NSMaxRange(run) {
                var inFragment = NSRange()
                let fragment = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: &inFragment)
                let part = NSIntersectionRange(run, inFragment)
                guard part.length > 0 else { break }
                let bounds = manager.boundingRect(forGlyphRange: part, in: container)
                let baseline = fragment.minY + manager.location(forGlyphAt: part.location).y
                let top = baseline - font.ascender - 2, bottom = baseline - font.descender + 2
                if bounds.width > 0.5 {
                    theme.chipBackground.setFill()
                    let pad = Self.chipPadding
                    NSBezierPath(roundedRect: NSRect(x: origin.x + bounds.minX - pad, y: origin.y + top, width: bounds.width + pad * 2, height: bottom - top),
                                 xRadius: 4, yRadius: 4).fill()
                }
                glyph = NSMaxRange(inFragment)
            }
        }
    }

    /// The bars left of the lines that changed.
    private func drawChanges(_ lines: ClosedRange<Int>, origin: NSPoint) {
        guard !changes.isEmpty else { return }
        let x = origin.x - 14
        for change in changes {
            if change.lines.isEmpty {
                guard lines.contains(change.lines.lowerBound) || lines.contains(change.lines.lowerBound - 1) else { continue }
                // Lines were taken out here: a mark between the two that stand.
                let y: CGFloat
                if let rect = markRect(change.lines.lowerBound) { y = rect.minY } else if let rect = markRect(change.lines.lowerBound - 1) { y = rect.maxY } else { continue }
                theme.deleted.setFill()
                let path = NSBezierPath()
                path.move(to: NSPoint(x: x, y: origin.y + y - 4))
                path.line(to: NSPoint(x: x + 6, y: origin.y + y))
                path.line(to: NSPoint(x: x, y: origin.y + y + 4))
                path.close()
                path.fill()
                continue
            }
            guard change.lines.lowerBound <= lines.upperBound, change.lines.upperBound > lines.lowerBound,
                  let top = markRect(change.lines.lowerBound), let bottom = markRect(change.lines.upperBound - 1) else { continue }
            (change.kind == .added ? theme.added : theme.modified).setFill()
            NSBezierPath(roundedRect: NSRect(x: x, y: origin.y + top.minY + 1, width: 3, height: max(4, bottom.maxY - top.minY - 2)),
                         xRadius: 1.5, yRadius: 1.5).fill()
        }
    }

    fileprivate func drawOverText(glyphs: NSRange, origin: NSPoint) {
        guard let lines = visibleLines(glyphs: glyphs) else { return }
        for index in lines {
            if let marker = looks[index].marker { drawMarker(marker, line: index, origin: origin) }
            if let rect = previewRect(index) { looks[index].preview?.figure?.draw(in: rect.offsetBy(dx: origin.x, dy: origin.y), theme: theme, mono: metrics.mono) }
        }
        let characters = manager.characterRange(forGlyphRange: glyphs, actualGlyphRange: nil)
        let selection = selectedRange()
        storage.enumerateAttribute(.markdownBox, in: characters) { value, range, _ in
            guard let box = value as? MarkdownBox, box.content != .anchor else { return }
            let rect = boxRect(box, at: range.location).offsetBy(dx: origin.x, dy: origin.y)
            draw(box, in: rect)
            if selection.length > 0, NSLocationInRange(range.location, selection) {
                theme.selection.withAlphaComponent(0.45).setFill()
                rect.fill(using: .sourceOver)
            }
        }
        drawLanguageLabels(lines, origin: origin)
    }

    private func draw(_ box: MarkdownBox, in rect: NSRect) {
        switch box.content {
        case .anchor:
            break
        case .image(let url):
            guard let image = images.image(at: url) else { return }
            NSGraphicsContext.saveGraphicsState()
            NSBezierPath(roundedRect: rect, xRadius: 5, yRadius: 5).addClip()
            image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true,
                       hints: [.interpolation: NSImageInterpolation.high.rawValue])
            NSGraphicsContext.restoreGraphicsState()
        case .badge(let label, let message, let color):
            MarkdownBadge.draw(label: label, message: message, color: color, in: rect)
        case .placeholder(let name):
            theme.chipBackground.setFill()
            NSBezierPath(roundedRect: rect, xRadius: 5, yRadius: 5).fill()
            let attributes: [NSAttributedString.Key: Any] = [.font: MarkdownStyler.placeholderFont, .foregroundColor: theme.secondary]
            var x = rect.minX + 7
            if let symbol = NSImage(systemSymbolName: "photo", accessibilityDescription: nil)?
                .withSymbolConfiguration(NSImage.SymbolConfiguration(pointSize: 11, weight: .regular)) {
                let size = symbol.size
                let tinted = NSImage(size: size, flipped: false) { bounds in
                    symbol.draw(in: bounds)
                    self.theme.secondary.set()
                    bounds.fill(using: .sourceAtop)
                    return true
                }
                tinted.draw(in: NSRect(x: x, y: rect.midY - size.height / 2, width: size.width, height: size.height), from: .zero,
                            operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                x += size.width + 5
            }
            let style = NSMutableParagraphStyle()
            style.lineBreakMode = .byTruncatingTail
            var withStyle = attributes
            withStyle[.paragraphStyle] = style
            let height = ceil(MarkdownStyler.placeholderFont.ascender - MarkdownStyler.placeholderFont.descender)
            (name as NSString).draw(in: NSRect(x: x, y: rect.midY - height / 2, width: rect.maxX - x - 6, height: height), withAttributes: withStyle)
        case .table(let table):
            styler?.layout(ofTable: table, reveal: reveal)?.draw(at: rect.origin, theme: theme)
        case .formula, .diagram:
            box.figure?.draw(in: rect, theme: theme, mono: metrics.mono)
        }
    }

    private func drawMarker(_ marker: MarkdownLineLook.Marker, line index: Int, origin: NSPoint) {
        guard let rect = lineRect(index) else { return }
        let look = looks[index]
        let baseline = origin.y + rect.minY + look.gapBefore + look.spaceBefore + look.baseline
        let right = origin.x + look.markerX + metrics.listIndent - (metrics.base * 0.55).rounded()
        let font = metrics.body
        switch marker {
        case .bullet(let level):
            let size = (metrics.base * 0.36).rounded()
            let dot = NSRect(x: right - size, y: baseline - font.xHeight / 2 - size / 2, width: size, height: size)
            theme.text.withAlphaComponent(0.72).set()
            switch level % 3 {
            case 0: NSBezierPath(ovalIn: dot).fill()
            case 1:
                let ring = NSBezierPath(ovalIn: dot.insetBy(dx: 0.6, dy: 0.6))
                ring.lineWidth = 1.2
                ring.stroke()
            default: NSBezierPath(rect: dot.insetBy(dx: 0.4, dy: 0.4)).fill()
            }
        case .number(let text):
            let attributes: [NSAttributedString.Key: Any] = [
                .font: NSFont.monospacedDigitSystemFont(ofSize: font.pointSize, weight: .regular), .foregroundColor: theme.secondary,
            ]
            let width = (text as NSString).size(withAttributes: attributes).width
            (text as NSString).draw(at: NSPoint(x: right - width + 2, y: baseline - font.ascender), withAttributes: attributes)
        case .task(let checked):
            let box = checkboxRect(line: index, origin: origin) ?? .zero
            let path = NSBezierPath(roundedRect: box.insetBy(dx: 0.75, dy: 0.75), xRadius: 3.5, yRadius: 3.5)
            if checked {
                theme.accent.setFill()
                path.fill()
                let tick = NSBezierPath()
                tick.move(to: NSPoint(x: box.minX + box.width * 0.26, y: box.minY + box.height * 0.52))
                tick.line(to: NSPoint(x: box.minX + box.width * 0.43, y: box.minY + box.height * 0.69))
                tick.line(to: NSPoint(x: box.minX + box.width * 0.75, y: box.minY + box.height * 0.33))
                tick.lineWidth = 1.7
                tick.lineCapStyle = .round
                tick.lineJoinStyle = .round
                NSColor.white.setStroke()
                tick.stroke()
            } else {
                theme.text.withAlphaComponent(0.4).setStroke()
                path.lineWidth = 1.3
                path.stroke()
            }
        }
    }

    /// Where the tick box of a task stands, in the view when `origin` is the text container's.
    private func checkboxRect(line index: Int, origin: NSPoint) -> NSRect? {
        guard index < looks.count, case .task = looks[index].marker, let rect = lineRect(index) else { return nil }
        let look = looks[index]
        let baseline = origin.y + rect.minY + look.gapBefore + look.spaceBefore + look.baseline
        let size = (metrics.base * 0.95).rounded()
        let right = origin.x + look.markerX + metrics.listIndent - (metrics.base * 0.45).rounded()
        return NSRect(x: right - size, y: (baseline - metrics.body.capHeight / 2 - size / 2).rounded(), width: size, height: size)
    }

    /// The name of a block's language, in its top right corner, while the block is not being edited.
    private func drawLanguageLabels(_ lines: ClosedRange<Int>, origin: NSPoint) {
        var index = lines.lowerBound
        while index <= lines.upperBound {
            defer { index += 1 }
            guard case .code(let block) = looks[index].panel, case .fenceOpen = document.lines[index].kind, looks[index].collapsed else { continue }
            let info = document.codeBlocks[block]
            guard info.flavor == .fenced, !info.language.isEmpty, let panel = panelRect(at: index) else { continue }
            let attributes: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: 10.5, weight: .medium), .foregroundColor: theme.tertiary]
            let size = (info.language as NSString).size(withAttributes: attributes)
            let x = panel.maxX - size.width - 10
            // Not over a first line that reaches this far.
            if index + 1 < document.lines.count, document.lines[index + 1].range.count > 0, index + 1 < info.lines.upperBound {
                let glyph = manager.glyphIndexForCharacter(at: document.lines[index + 1].range.lowerBound)
                if manager.lineFragmentUsedRect(forGlyphAt: glyph, effectiveRange: nil).maxX > x - 12 { continue }
            }
            (info.language as NSString).draw(at: NSPoint(x: origin.x + x, y: origin.y + panel.minY + 6), withAttributes: attributes)
        }
    }

    // MARK: The caret

    /// The font of the text the caret stands in.
    private func caretFont(at index: Int) -> NSFont {
        guard !document.lines.isEmpty else { return metrics.body }
        let line = document.lines[document.lineIndex(at: index)]
        func shown(_ position: Int) -> NSFont? {
            guard position >= line.range.lowerBound, position < line.range.upperBound, position < storage.length,
                  storage.attribute(.markdownHidden, at: position, effectiveRange: nil) == nil,
                  storage.attribute(.markdownBox, at: position, effectiveRange: nil) == nil else { return nil }
            return storage.attribute(.font, at: position, effectiveRange: nil) as? NSFont
        }
        if let font = shown(index - 1) ?? shown(index) { return font }
        switch line.kind {
        case .heading(let level, _, _): return metrics.headingFont(level)
        case .code, .fenceOpen, .fenceClose: return metrics.mono
        default: return metrics.body
        }
    }

    /// The caret as tall as the text it stands in. The text system makes it as tall as the line, and a line here
    /// has room above and below it, or a picture in it.
    func caretRect(for proposed: NSRect) -> NSRect {
        let index = selectedRange().location
        let length = storage.length
        guard length > 0, proposed.height > 0 else { return proposed }
        let origin = textContainerOrigin
        let font = caretFont(at: index)
        let ascent = ceil(font.ascender) + 2, descent = ceil(-font.descender) + 2
        // The baseline of the line fragment the caret was put in.
        for candidate in [index, index - 1] where candidate >= 0 && candidate < length {
            let glyph = manager.glyphIndexForCharacter(at: candidate)
            let fragment = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
            let top = origin.y + fragment.minY
            guard proposed.midY >= top - 0.5, proposed.midY <= top + fragment.height + 0.5 else { continue }
            let baseline = top + manager.location(forGlyphAt: glyph).y
            let minY = max(top, baseline - ascent), maxY = min(top + fragment.height, baseline + descent)
            guard maxY > minY else { return proposed }
            return NSRect(x: proposed.minX, y: minY, width: proposed.width, height: maxY - minY)
        }
        // The empty line after the last line break.
        let height = min(proposed.height, ascent + descent)
        return NSRect(x: proposed.minX, y: proposed.minY + ((proposed.height - height) / 2).rounded(), width: proposed.width, height: height)
    }

    // No drawInsertionPoint(in:color:turnedOn:) override: with one, AppKit leaves its caret view aside and draws the
    // caret into the page on every blink, which on macOS 27 held about 115 MB of graphics memory for as long as the
    // page had the caret. The caret view gets the height of the text it stands in from fitInsertionIndicator().

    /// No caret before it was put somewhere: a file just opened is a page, and its first line may not even show.
    override var shouldDrawInsertionPoint: Bool { caretPlaced && super.shouldDrawInsertionPoint }

    override func updateInsertionPointStateAndRestartTimer(_ restartFlag: Bool) {
        super.updateInsertionPointStateAndRestartTimer(restartFlag)
        fitInsertionIndicator()
    }

    /// The caret was put somewhere: the system's view for it, hidden until then, shows again.
    private func showInsertionIndicator() {
        guard #available(macOS 14.0, *), window?.firstResponder === self, selectedRange().length == 0 else { return }
        for case let indicator as NSTextInsertionIndicator in subviews where indicator.displayMode == .hidden {
            indicator.displayMode = .automatic
        }
    }

    /// Where the system shows the caret with a view of its own, that view gets the same height.
    private func fitInsertionIndicator() {
        guard #available(macOS 14.0, *) else { return }
        for case let indicator as NSTextInsertionIndicator in subviews {
            if !caretPlaced { indicator.displayMode = .hidden }
            let fitted = caretRect(for: indicator.frame)
            if fitted != indicator.frame { indicator.frame = fitted }
        }
    }

    // MARK: The pointer

    private var trackingArea: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(area)
        trackingArea = area
    }

    /// A hand over what a click follows or ticks: a link (with ⌘ while the text can be typed in), a task's box.
    override func mouseMoved(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if pointsAtSomethingToClick(point, flags: event.modifierFlags) {
            NSCursor.pointingHand.set()
        } else {
            super.mouseMoved(with: event)
        }
    }

    private func pointsAtSomethingToClick(_ point: NSPoint, flags: NSEvent.ModifierFlags) -> Bool {
        guard !document.lines.isEmpty, storage.length > 0, let container = textContainer else { return false }
        if flags.contains(.command) || !isEditable, link(at: point) != nil { return true }
        guard isEditable else { return false }
        let origin = textContainerOrigin
        let glyph = manager.glyphIndex(for: NSPoint(x: point.x - origin.x, y: point.y - origin.y), in: container)
        let index = document.lineIndex(at: min(manager.characterIndexForGlyph(at: glyph), storage.length - 1))
        return checkboxRect(line: index, origin: origin)?.insetBy(dx: -3, dy: -3).contains(point) ?? false
    }

    override func flagsChanged(with event: NSEvent) {
        super.flagsChanged(with: event)
        // ⌘ pressed or let go over a link.
        guard let window, window.isKeyWindow else { return }
        let point = convert(window.mouseLocationOutsideOfEventStream, from: nil)
        guard visibleRect.contains(point) else { return }
        if pointsAtSomethingToClick(point, flags: event.modifierFlags) { NSCursor.pointingHand.set() } else { NSCursor.iBeam.set() }
    }

    // MARK: Finding

    /// Marks what a search found, and brings the match the search is at into view.
    func showMatches(_ ranges: [NSRange], current: NSRange?, reveal: Bool) {
        let now = current.map { $0.location..<NSMaxRange($0) }
        if now != found {
            found = now
            updateReveal()
        }
        let length = storage.length
        manager.removeTemporaryAttribute(.backgroundColor, forCharacterRange: NSRange(location: 0, length: length))
        for range in ranges where NSMaxRange(range) <= length {
            manager.addTemporaryAttribute(.backgroundColor, value: theme.searchMatch, forCharacterRange: range)
        }
        guard let current, NSMaxRange(current) <= length else { return }
        manager.addTemporaryAttribute(.backgroundColor, value: theme.searchCurrent, forCharacterRange: current)
        if reveal { scrollRangeToVisible(current) }
    }

    // MARK: Scrolling with the source

    /// What covers the top of the scroll view (the window's title bar and the viewer's header, which the scroll
    /// view keeps clear of with an inset): what shows starts below it.
    private var coveredTop: CGFloat { enclosingScrollView?.contentInsets.top ?? 0 }

    /// What shows of the page, from its top to its bottom.
    private var shown: (top: CGFloat, height: CGFloat) {
        guard let clip = enclosingScrollView?.contentView.bounds else { return (visibleRect.minY, visibleRect.height) }
        return (clip.minY + coveredTop, clip.height - coveredTop)
    }

    /// The line at the top of what shows, and how far into it the top is (0 up to 1).
    /// - Parameter share: how far down what shows, for a line further down than its top.
    func topLinePosition(down share: CGFloat = 0) -> (line: Int, fraction: CGFloat) {
        guard !document.lines.isEmpty, storage.length > 0, let container = textContainer else { return (0, 0) }
        let y = shown.top + shown.height * share - textContainerOrigin.y
        guard y > 0 else { return (0, 0) }
        let glyph = manager.glyphIndex(for: NSPoint(x: 0, y: y), in: container)
        let index = document.lineIndex(at: manager.characterIndexForGlyph(at: glyph))
        guard let rect = lineRect(index), rect.height > 0 else { return (index, 0) }
        return (index, min(max((y - rect.minY) / rect.height, 0), 0.999))
    }

    /// Scrolls so that the line is at the top of what shows, `fraction` of its height above the top.
    func scroll(toLine index: Int, fraction: CGFloat) {
        guard !document.lines.isEmpty, let scrollView = enclosingScrollView else { return }
        let line = min(max(0, index), document.lines.count - 1)
        var y: CGFloat = 0
        if line > 0 || fraction > 0, let rect = lineRect(line) {
            y = textContainerOrigin.y + rect.minY + rect.height * fraction
        }
        scroll(toY: y, in: scrollView)
    }

    /// Brings a line into view when it is not, a third down what shows.
    func reveal(line index: Int) {
        guard let scrollView = enclosingScrollView, let rect = markRect(index) else { return }
        let y = textContainerOrigin.y + rect.minY
        if y < shown.top + 20 || y + rect.height > shown.top + shown.height - 40 { scroll(toY: y - shown.height * 0.3, in: scrollView) }
    }

    /// Which of `lines`, in their order, is the first to start below the top of what shows; going back, the last to start above it
    /// or in its upper quarter.
    func nextLine(of lines: [Int], forward: Bool) -> Int? {
        let there = topLinePosition(down: forward ? 0 : 0.25).line
        // The rows of a table, and the lines of a figure, all stand in the place of its first line: which is where, is asked of
        // the layout.
        let block = document.tables.first { $0.lines.contains(there) }?.lines ?? drawnLines(there)
        func place(_ line: Int) -> CGFloat { ((markRect(line)?.minY ?? 0) + textContainerOrigin.y - shown.top) / max(1, shown.height) }
        if forward { return lines.firstIndex { $0 > there && (block?.contains($0) != true || place($0) > 0) } }
        return lines.lastIndex { $0 < there || (block?.contains($0) == true && place($0) < 0.25) }
    }

    /// The caret goes to a line, though nobody has put it anywhere: what is typed goes there, and until then the page shows as it
    /// reads.
    func restCaret(atLine index: Int) {
        guard document.lines.indices.contains(index) else { return }
        if cellEditor != nil { closeCellEditor(focusPage: window?.firstResponder === cellEditor) }
        var at = document.lines[index].textStart
        // In a row of a table drawn as one, the text of its first cell.
        if let cell = MarkdownTables.cell(at: at, in: document, text: string as NSString) { at = cell.range.lowerBound }
        isSyncing = true
        setSelectedRange(NSRange(location: at, length: 0))
        isSyncing = false
        guard caretPlaced else { return }
        caretPlaced = false
        updateReveal()
        updateInsertionPointStateAndRestartTimer(false)
    }

    /// Scrolls so that `y` is at the top of what shows, or as near as the page's ends let it.
    private func scroll(toY y: CGFloat, in scrollView: NSScrollView) {
        let top = coveredTop
        // A line was just laid out (to find where it is), but the view grows to it only later: grow it now, or
        // the scroll would stop at its old end.
        if y - top > frame.height - scrollView.contentView.bounds.height { sizeToFit() }
        let limit = max(-top, frame.height - scrollView.contentView.bounds.height + scrollView.contentInsets.bottom)
        scrollView.contentView.scroll(to: NSPoint(x: 0, y: min(max(-top, y - top), limit)))
        scrollView.reflectScrolledClipView(scrollView.contentView)
    }

    /// The selection as lines and columns of the source, for the text's other view.
    func position(of offset: Int) -> TextPosition {
        guard !document.lines.isEmpty else { return TextPosition(row: 0, column: 0) }
        let index = document.lineIndex(at: offset)
        let line = document.lines[index]
        return TextPosition(row: index, column: min(max(0, offset - line.range.lowerBound), line.range.count))
    }

    func offset(of position: TextPosition) -> Int {
        guard !document.lines.isEmpty else { return 0 }
        let line = document.lines[min(max(0, position.row), document.lines.count - 1)]
        return line.range.lowerBound + min(max(0, position.column), line.range.count)
    }

    // MARK: Appearance

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshTheme()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil, cellEditor != nil { closeCellEditor(focusPage: false) }
        NotificationCenter.default.removeObserver(self, name: .difSchemeChanged, object: nil)
        if window != nil {
            NotificationCenter.default.addObserver(self, selector: #selector(schemeChanged), name: .difSchemeChanged, object: nil)
            refreshTheme()
        }
    }

    @objc private func schemeChanged() { refreshTheme() }

    private func refreshTheme() {
        let dark = effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        guard dark != theme.isDark || ThemeLibrary.shared.revision != theme.revision else { return }
        setLook(theme: MarkdownTheme(dark: dark), metrics: metrics)
        enclosingScrollView?.backgroundColor = theme.background
    }

    // MARK: Clicks

    /// Handles a click that is not for the text: a tick box, a table, a link.
    private func handleClick(at point: NSPoint, event: NSEvent) -> Bool {
        guard !document.lines.isEmpty, let container = textContainer else { return false }
        let origin = textContainerOrigin
        let inContainer = NSPoint(x: point.x - origin.x, y: point.y - origin.y)
        let glyph = manager.glyphIndex(for: inContainer, in: container)
        let character = min(manager.characterIndexForGlyph(at: glyph), max(0, storage.length - 1))
        let index = document.lineIndex(at: character)
        if isEditable, let box = checkboxRect(line: index, origin: origin), box.insetBy(dx: -3, dy: -3).contains(point) {
            toggleTask(line: index)
            return true
        }
        guard storage.length > 0 else { return false }
        // A table's cell opens for typing where it was clicked (#42).
        if isEditable, !event.modifierFlags.contains(.command), let cell = tableCell(at: point) {
            let columns = document.tables[cell.table].rows[cell.row].count
            editCell(table: cell.table, row: cell.row, column: cell.column, at: cell.column < columns ? .drawn(point) : .end)
            return true
        }
        if event.modifierFlags.contains(.command) || !isEditable, let link = link(at: point) {
            onOpenLink?(link)
            return true
        }
        return false
    }

    // MARK: Context menu

    /// The system's menu (cut, copy, paste, spelling, services…) with Markdown's own items before it: the link
    /// under the pointer, then bold, italic, strikethrough and inline code while the page can be edited.
    override func menu(for event: NSEvent) -> NSMenu? {
        let point = convert(event.locationInWindow, from: nil)
        let cell = link(at: point) == nil ? tableCell(at: point) : nil
        // The system's items; asking for them moves the caret to the click.
        let menu = super.menu(for: event) ?? NSMenu()
        if let cell {
            let columns = document.tables[cell.table].rows[cell.row].count
            editCell(table: cell.table, row: cell.row, column: cell.column, at: cell.column < columns ? .drawn(point) : .end)
            if cellEditor != nil { return cellMenu(base: menu) }
        }
        var items: [NSMenuItem] = []
        if let link = link(at: convert(event.locationInWindow, from: nil)) {
            items.append(ClosureMenuItem(L("Open Link", "打开链接")) { [weak self] in self?.onOpenLink?(link) })
            items.append(ClosureMenuItem(L("Copy Link Address", "复制链接地址")) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(link, forType: .string)
            })
            items.append(.separator())
        }
        if isEditable {
            items.append(ClosureMenuItem(L("Bold", "加粗"), key: "b", modifiers: .command) { [weak self] in self?.toggle(.strong, marker: "**") })
            items.append(ClosureMenuItem(L("Italic", "斜体"), key: "i", modifiers: .command) { [weak self] in self?.toggle(.emphasis, marker: "*") })
            items.append(ClosureMenuItem(L("Strikethrough", "删除线")) { [weak self] in self?.toggle(.strike, marker: "~~") })
            items.append(ClosureMenuItem(L("Inline Code", "行内代码")) { [weak self] in self?.toggle(.code, marker: "`") })
            items.append(.separator())
        }
        if onOutline != nil {
            items.append(ClosureMenuItem(L("Outline…", "大纲…"), key: KeyLabel.function(12), modifiers: .command) { [weak self] in self?.onOutline?() })
        }
        if onExport != nil {
            items.append(ClosureMenuItem(L("Export as HTML…", "导出为 HTML…")) { [weak self] in self?.onExport?(.html) })
            items.append(ClosureMenuItem(L("Export as PDF…", "导出为 PDF…")) { [weak self] in self?.onExport?(.pdf) })
        }
        if onOutline != nil || onExport != nil { items.append(.separator()) }
        for (index, item) in items.enumerated() { menu.insertItem(item, at: index) }
        return menu
    }

    /// Where the link under a point leads.
    func link(at point: NSPoint) -> String? {
        guard storage.length > 0, let container = textContainer else { return nil }
        let origin = textContainerOrigin
        let inContainer = NSPoint(x: point.x - origin.x, y: point.y - origin.y)
        var fraction: CGFloat = 0
        let glyph = manager.glyphIndex(for: inContainer, in: container, fractionOfDistanceThroughGlyph: &fraction)
        guard manager.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container).insetBy(dx: -1, dy: -1).contains(inContainer)
                || isInsideBox(glyph: glyph, point: inContainer) else { return nil }
        let character = manager.characterIndexForGlyph(at: glyph)
        guard character < storage.length else { return nil }
        return storage.attribute(.markdownLink, at: character, effectiveRange: nil) as? String
    }

    private func isInsideBox(glyph: Int, point: NSPoint) -> Bool {
        let character = manager.characterIndexForGlyph(at: glyph)
        guard character < storage.length, let box = storage.attribute(.markdownBox, at: character, effectiveRange: nil) as? MarkdownBox else { return false }
        return boxRect(box, at: character).contains(point)
    }

    /// Ticks a task or takes its tick away.
    func toggleTask(line index: Int) {
        guard index < document.lines.count else { return }
        for prefix in document.lines[index].prefixes {
            guard case .item(_, _, _, _, let task?) = prefix, task.box.count == 3 else { continue }
            let selection = selectedRange(), placed = caretPlaced
            replace(NSRange(location: task.box.lowerBound + 1, length: 1), with: task.checked ? " " : "x", select: selection)
            // A tick is not the caret being put anywhere.
            if !placed, caretPlaced {
                caretPlaced = false
                updateReveal()
                updateInsertionPointStateAndRestartTimer(false)
            }
        }
    }
}

/// The rendered view with its scroller.
final class MarkdownView: NSView {
    let textView: MarkdownTextView
    let scrollView = NSScrollView()
    /// Called whenever the view shows another part of the text, for a view beside it to follow.
    var onScrolled: (() -> Void)?
    /// Called when it is scrolled by hand.
    var onUserScroll: (() -> Void)?
    private var isLaidOut = false
    private var laidOutActions: [() -> Void] = []

    override var isFlipped: Bool { true }

    /// - Parameter width: how wide the view is going to be, if that is known: text it gets before it has its place is laid out
    ///   for that width at once, and not a second time.
    init(theme: MarkdownTheme, metrics: MarkdownMetrics, width: CGFloat = 0) {
        textView = MarkdownTextView(theme: theme, metrics: metrics)
        super.init(frame: NSRect(x: 0, y: 0, width: width > 1 ? width : 600, height: 400))
        scrollView.drawsBackground = true
        scrollView.backgroundColor = theme.background
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.scrollerStyle = .overlay
        scrollView.autoresizingMask = [.width, .height]
        // Sized before it holds the text, or the text view would keep the difference between its width and the
        // clip view's (zero until then) through every resize: the page would be 600 points wider than the view.
        scrollView.frame = bounds
        scrollView.documentView = textView
        fitTextWidth()
        addSubview(scrollView)
        scrollView.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(clipBoundsChanged), name: NSView.boundsDidChangeNotification,
                                               object: scrollView.contentView)
        // A scroll view as AppKit has it tells of the start of a gesture only, and with this one of an ordinary mouse's wheel too.
        NotificationCenter.default.addObserver(self, selector: #selector(scrolledByHand), name: NSScrollView.didLiveScrollNotification,
                                               object: scrollView)
        textView.onScrollKey = { [weak self] in self?.scrolledByHand() }
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    @objc private func clipBoundsChanged() { onScrolled?() }

    @objc private func scrolledByHand() { onUserScroll?() }

    /// Runs `action` once the view has its size in a window, at once if it does: where a line of the page is depends on how wide
    /// the page is.
    func whenLaidOut(_ action: @escaping () -> Void) {
        if isLaidOut, window != nil { action() } else { laidOutActions.append(action) }
    }

    override func layout() {
        super.layout()
        scrollView.frame = bounds
        fitTextWidth()
        guard window != nil, bounds.width > 1, bounds.height > 1 else { return }
        isLaidOut = true
        let actions = laidOutActions
        laidOutActions = []
        actions.forEach { $0() }
    }

    /// The text is as wide as what shows of it, and its column is centred in that. It starts at the clip view's
    /// top: setting its insets before it had a superview moved it up by twice their height (the text system kept
    /// its top where it was in unflipped coordinates), which hid the start of a page scrolled to its top.
    private func fitTextWidth() {
        if textView.frame.origin != .zero { textView.setFrameOrigin(.zero) }
        let width = scrollView.contentSize.width
        guard width > 0, abs(textView.frame.width - width) > 0.5 else { return }
        textView.setFrameSize(NSSize(width: width, height: textView.frame.height))
    }
}
