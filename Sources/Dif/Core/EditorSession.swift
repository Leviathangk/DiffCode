import Foundation

/// The editing state of the file on screen: undo history, what has been written, and what it takes to
/// write the text back exactly. The text itself is one of the document's buffers, which the canvas draws,
/// so an edit changes what is on screen with no copy in between: the right one, or, comparing two texts (#135),
/// either, each with a session of its own.
final class EditorSession {
    typealias Selection = (anchor: TextPosition, head: TextPosition)

    enum Kind { case typing, deleting, other }

    /// One replacement, enough to make it again or take it back.
    struct Change {
        var from: TextPosition
        /// End of the replaced text, before the change.
        var removedEnd: TextPosition
        /// End of the new text, after the change.
        var insertedEnd: TextPosition
        var removed: String
        var inserted: String
    }

    /// What one ⌘Z takes back: a run of typing, a paste, an indent of several lines…
    struct Group {
        var changes: [Change]
        var kind: Kind
        var selectionBefore: Selection
        var selectionAfter: Selection
        /// Whether the last line ended with a line break before and after, when the group changed that.
        var finalNewline: (before: Bool, after: Bool)?
        var time: TimeInterval
        /// Of a file in three panes (#178), what was decided about its conflicts before the group, or, while the group is
        /// undone, after it.
        var merge: ThreeWayMerge?
    }

    /// What an edit did to the lines, for redrawing them.
    struct Outcome {
        var raw: LineEdit
        var change: LineEdit
        /// Lines whose colours were recomputed (an opened comment can recolour many).
        var recoloured: Range<Int>
        var end: TextPosition
    }

    static let undoLimit = 300

    let root: URL
    let path: String
    let document: DiffDocument
    /// The side of the document it edits.
    private(set) var side = Side.right
    /// One of two texts compared with each other (#135): it is in no file, and is never written.
    let isLooseText: Bool
    /// What the text is coloured as, when it is not what the document is.
    var language: LanguageSpec?
    var buffer: TextBuffer { document.buffer(side) }
    private(set) var format: TextFormat
    private(set) var crlf: [Bool]?
    /// The left side's bytes, which the text is diffed against as it changes.
    let base: Data?
    let ignoreWhitespace: Bool
    /// What the file held when it was last read or written here.
    private(set) var diskFingerprint: Data
    /// For a file on another computer (#13), written without waiting for the answer: what `cksum` prints for it
    /// once the writes on their way are done, which the next write checks there first.
    private(set) var diskChecksum: String?
    /// What the file there is known to hold: as read, or as written and answered.
    private(set) var confirmed: (fingerprint: Data, checksum: String)?
    /// Writes sent there; an answer to an earlier one than the last says less than the last one's will.
    private(set) var remoteWritesSent = 0

    /// Counts changes to the text, to tell whether what is on screen has been written and whether a diff is still current.
    private(set) var version = 0
    private(set) var savedVersion = 0
    var isDirty: Bool { version != savedVersion }
    /// Edited here at some point since it was opened.
    private(set) var hasEdits = false

    private var undoStack: [Group] = []
    private var redoStack: [Group] = []
    /// The last group may still take more typing.
    private var groupOpen = false
    var canUndo: Bool { !undoStack.isEmpty }
    var canRedo: Bool { !redoStack.isEmpty }
    /// How many steps there are to undo.
    var undoDepth: Int { undoStack.count }

    /// Text an input method is composing. It sits in the buffer so that it is drawn in place,
    /// but it is not part of the file: nothing is saved or diffed while it is there.
    private(set) var marked: (row: Int, range: Range<Int>)?

    private(set) lazy var indentUnit = TextEditing.indentUnit(for: buffer.lines)

    /// UTF-16 offset of each line's start, for the input method's ranges; valid below `validStarts`.
    private var lineStarts: [Int] = [0]
    private var validStarts = 1

    var url: URL { root.appendingPathComponent(path) }
    var isPlainFile: Bool { document.isPlainFile }

    init?(document: DiffDocument, root: URL, path: String, ignoreWhitespace: Bool) {
        guard let info = document.editing, info.readOnlyReason == nil, case .text = document.content,
              document.right !== TextBuffer.empty, !document.right.lines.isEmpty else { return nil }
        self.document = document
        isLooseText = false
        self.root = root
        self.path = path
        self.ignoreWhitespace = ignoreWhitespace
        format = info.format
        crlf = info.crlf
        base = info.base
        diskFingerprint = info.fingerprint
        diskChecksum = info.checksum
        confirmed = info.checksum.map { (info.fingerprint, $0) }
    }

    /// A session for a side of two texts compared with each other (#135).
    init(looseText side: Side, of document: DiffDocument) {
        self.document = document
        self.side = side
        isLooseText = true
        root = URL(fileURLWithPath: "/")
        path = ""
        ignoreWhitespace = false
        format = TextFormat()
        base = nil
        diskFingerprint = Data()
    }

    /// The document's sides were exchanged: the text it edits is on the other one now.
    func followSwap() {
        closeGroup()
        side = side.other
    }

    // MARK: Editing

    /// Replaces text and records it for undo. `selection` is what undoing restores.
    @discardableResult
    func replace(from: TextPosition, to: TextPosition, with text: String, kind: Kind, selection: Selection) -> Outcome {
        let lines = buffer.lines
        let a = TextEditing.clamp(min(from, to), in: lines), b = TextEditing.clamp(max(from, to), in: lines)
        let removed = TextEditing.text(lines, from: a, to: b)
        let merge = document.threeWay?.merge
        let outcome = apply(from: a, to: b, text: text)
        record(merge, Change(from: a, removedEnd: b, insertedEnd: outcome.end, removed: removed, inserted: text),
               kind: kind, before: selection, after: (outcome.end, outcome.end))
        return outcome
    }

    /// Several replacements as one undo step, each given in the text as it stands after the ones before it.
    func replace(_ edits: [(from: TextPosition, to: TextPosition, text: String)], selection: Selection, after: Selection) -> [Outcome] {
        guard !edits.isEmpty else { return [] }
        let merge = document.threeWay?.merge
        var changes: [Change] = []
        var outcomes: [Outcome] = []
        for edit in edits {
            let lines = buffer.lines
            let a = TextEditing.clamp(min(edit.from, edit.to), in: lines), b = TextEditing.clamp(max(edit.from, edit.to), in: lines)
            let removed = TextEditing.text(lines, from: a, to: b)
            let outcome = apply(from: a, to: b, text: edit.text)
            changes.append(Change(from: a, removedEnd: b, insertedEnd: outcome.end, removed: removed, inserted: edit.text))
            outcomes.append(outcome)
        }
        closeGroup()
        push(Group(changes: changes, kind: .other, selectionBefore: selection, selectionAfter: after, time: Self.now, merge: merge))
        return outcomes
    }

    /// Something was decided about a conflict of a file in three panes (#178) without a change of the text, as one undo
    /// step: what the file holds may be another now. `before`: how the conflicts were.
    func decided(from before: ThreeWayMerge, selection: Selection) {
        closeGroup()
        push(Group(changes: [], kind: .other, selectionBefore: selection, selectionAfter: selection, time: Self.now, merge: before))
        version += 1
    }

    /// What was decided about the conflicts before the group, or after it, comes back with the group undone or made again.
    /// `now`: how it was when that began.
    private func exchangeMerge(_ group: inout Group, now: ThreeWayMerge?) {
        guard let threeWay = document.threeWay, let other = group.merge else { return }
        group.merge = now
        threeWay.restore(other, in: document)
        version += 1
    }

    /// Whether the file ends with a line break, as part of the last undo step (a rollback at the end of the file needs it).
    func setFinalNewline(_ value: Bool) {
        guard value != format.finalNewline else { return }
        let before = format.finalNewline
        format.finalNewline = value
        version += 1
        if !undoStack.isEmpty { undoStack[undoStack.count - 1].finalNewline = (before, value) }
    }

    /// Ends the run of typing that keystrokes are being added to: the caret moved, or something else happened.
    func closeGroup() { groupOpen = false }

    @discardableResult
    func undo() -> (outcomes: [Outcome], selection: Selection)? {
        guard marked == nil, var group = undoStack.popLast() else { return nil }
        closeGroup()
        let merge = document.threeWay?.merge
        var outcomes: [Outcome] = []
        for change in group.changes.reversed() {
            outcomes.append(apply(from: change.from, to: change.insertedEnd, text: change.removed))
        }
        if let finalNewline = group.finalNewline { format.finalNewline = finalNewline.before }
        exchangeMerge(&group, now: merge)
        redoStack.append(group)
        return (outcomes, group.selectionBefore)
    }

    @discardableResult
    func redo() -> (outcomes: [Outcome], selection: Selection)? {
        guard marked == nil, var group = redoStack.popLast() else { return nil }
        closeGroup()
        let merge = document.threeWay?.merge
        var outcomes: [Outcome] = []
        for change in group.changes {
            outcomes.append(apply(from: change.from, to: change.removedEnd, text: change.inserted))
        }
        if let finalNewline = group.finalNewline { format.finalNewline = finalNewline.after }
        exchangeMerge(&group, now: merge)
        undoStack.append(group)
        return (outcomes, group.selectionAfter)
    }

    /// Replaces the whole text with what is on disk now, as one undo step, so that ⌘Z brings back what was here.
    /// The text then matches the file again.
    func takeDiskVersion(_ text: EditableText, data: Data, selection: Selection) -> Outcome {
        let outcome = replace(from: TextPosition(row: 0, column: 0), to: endOfText, with: text.lines.joined(separator: "\n"),
                              kind: .other, selection: selection)
        closeGroup()
        format = text.format
        crlf = text.crlf
        if crlf != nil, crlf!.count != buffer.lines.count { crlf = nil }
        didWrite(data)
        foundOnDisk(data)
        return outcome
    }

    /// The text was changed by something else, while nothing here was unsaved: it is simply the new text,
    /// and the history (which describes the old one) is dropped.
    func replaceWithoutHistory(_ text: EditableText, data: Data) -> Outcome {
        let outcome = apply(from: TextPosition(row: 0, column: 0), to: endOfText, text: text.lines.joined(separator: "\n"))
        format = text.format
        crlf = text.crlf
        if crlf != nil, crlf!.count != buffer.lines.count { crlf = nil }
        undoStack.removeAll()
        redoStack.removeAll()
        groupOpen = false
        didWrite(data)
        foundOnDisk(data)
        return outcome
    }

    // MARK: History across sessions

    /// An undo history, for a later session of the same text to take up: the file opened again, or read
    /// again because the diff's base moved.
    struct History {
        fileprivate var undo: [Group]
        fileprivate var redo: [Group]
        /// The bytes the history ends with.
        let fingerprint: Data
        /// In three panes (#178) the lines it ends with, what was merged, and what was decided about the conflicts.
        fileprivate var threeWay: (lines: [String], versions: ThreeWayMerge.Versions, merge: ThreeWayMerge)?
    }

    /// The history, while what is on screen is exactly what the file holds.
    var history: History? {
        guard hasEdits, !isDirty, marked == nil else { return nil }
        return History(undo: undoStack, redo: redoStack, fingerprint: diskFingerprint,
                       threeWay: document.threeWay.map { (buffer.lines, $0.versions, $0.merge) })
    }

    /// Takes up a history that ends with exactly this session's text. Returns whether it did.
    @discardableResult
    func adopt(_ history: History) -> Bool {
        guard !hasEdits, history.fingerprint == diskFingerprint else { return false }
        // The history of the text with git's markers in it is none of the text without them, nor is one of another merge.
        guard history.threeWay?.lines == document.threeWay.map({ _ in buffer.lines }),
              history.threeWay?.versions == document.threeWay?.versions else { return false }
        if let merge = history.threeWay?.merge { document.threeWay?.restore(merge, in: document) }
        undoStack = history.undo
        redoStack = history.redo
        hasEdits = true
        return true
    }

    /// Typing that could not be written, for a later session of the same file to carry on with.
    struct Unsaved {
        fileprivate let lines: [String]
        fileprivate let format: TextFormat
        fileprivate let crlf: [Bool]?
        fileprivate let undo: [Group]
        fileprivate let redo: [Group]
        /// What the file held when it was last read or written.
        fileprivate let fingerprint: Data
        /// Of a file in three panes (#178), what was merged there and what was decided about the conflicts in it.
        fileprivate let threeWay: (versions: ThreeWayMerge.Versions, merge: ThreeWayMerge)?
        /// Typed with a file in conflict in three panes: it is no text to go on with in two, nor the other way.
        var isThreeWay: Bool { threeWay != nil }

        /// Whether it can go on in a document as it is: the two are texts of the same kind, out of the same merge.
        func fits(_ document: DiffDocument) -> Bool { threeWay?.versions == document.threeWay?.versions }

        /// The same typing with git's markers for the conflicts still open in it, as the file would have them.
        var asInFile: Unsaved {
            guard let threeWay else { return self }
            let file = threeWay.merge.file(lines, crlf: crlf)
            return Unsaved(lines: file.lines, format: format, crlf: file.crlf, undo: [], redo: [], fingerprint: fingerprint, threeWay: nil)
        }

        /// The same typing, over a file that held `fingerprint` (a write sent there was not answered yes).
        func over(_ fingerprint: Data) -> Unsaved {
            Unsaved(lines: lines, format: format, crlf: crlf, undo: undo, redo: redo, fingerprint: fingerprint, threeWay: threeWay)
        }
    }

    var unsaved: Unsaved? {
        guard isDirty, marked == nil else { return nil }
        return Unsaved(lines: buffer.lines, format: format, crlf: crlf, undo: undoStack, redo: redoStack, fingerprint: diskFingerprint,
                       threeWay: document.threeWay.map { ($0.versions, $0.merge) })
    }

    /// Carries on with typing that could not be written. Over the text it was typed over, it simply comes back,
    /// unsaved, with its history. If the file has changed since, the file's text stays, and the typing is one ⌘Z
    /// away, as with any change underneath. Returns whether the file had changed.
    @discardableResult
    func resume(_ unsaved: Unsaved, selection: Selection) -> (outcomes: [Outcome], changedSince: Bool) {
        guard !hasEdits, marked == nil else { return ([], false) }
        // Typed with the file in three panes, and it shows in two now: as the file would have it, without the steps before.
        let unsaved = document.threeWay == nil ? unsaved.asInFile : unsaved
        let disk = (lines: buffer.lines, format: format, crlf: crlf, merge: document.threeWay?.merge)
        var outcomes = [apply(from: TextPosition(row: 0, column: 0), to: endOfText, text: unsaved.lines.joined(separator: "\n"))]
        format = unsaved.format
        crlf = unsaved.crlf
        undoStack = unsaved.undo
        redoStack = unsaved.redo
        groupOpen = false
        hasEdits = true
        if let merge = unsaved.threeWay?.merge { document.threeWay?.restore(merge, in: document) }
        guard unsaved.fingerprint != diskFingerprint else { return (outcomes, false) }
        outcomes.append(replace(from: TextPosition(row: 0, column: 0), to: endOfText, with: disk.lines.joined(separator: "\n"),
                                kind: .other, selection: selection))
        closeGroup()
        format = disk.format
        crlf = disk.crlf
        if let merge = disk.merge { document.threeWay?.restore(merge, in: document) }
        savedVersion = version
        return (outcomes, true)
    }

    var endOfText: TextPosition {
        let last = buffer.lines.count - 1
        return TextPosition(row: last, column: buffer.lines[last].utf16.count)
    }

    // MARK: Composition

    /// Shows `text` as the input method's composition, replacing the previous one, or starting at `position`.
    /// Not recorded, saved or diffed. An empty `text` ends the composition, leaving nothing behind.
    func setMarked(_ text: String, at position: TextPosition) -> Outcome {
        // A composition is one line; an input method has no business putting line breaks in it.
        let flat = text.replacingOccurrences(of: "\r\n", with: " ").replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: "\r", with: " ")
        let start: TextPosition, end: TextPosition
        if let marked {
            start = TextPosition(row: marked.row, column: marked.range.lowerBound)
            end = TextPosition(row: marked.row, column: marked.range.upperBound)
        } else {
            start = TextEditing.clamp(position, in: buffer.lines)
            end = start
        }
        let outcome = apply(from: start, to: end, text: flat, isComposed: true)
        let length = (flat as NSString).length
        marked = length > 0 ? (start.row, start.column..<(start.column + length)) : nil
        return outcome
    }

    /// Takes the composition out of the text again. Returns what it was and where it sat.
    func removeMarked() -> (text: String, at: TextPosition, outcome: Outcome)? {
        guard let marked else { return nil }
        let start = TextPosition(row: marked.row, column: marked.range.lowerBound)
        let end = TextPosition(row: marked.row, column: marked.range.upperBound)
        let text = TextEditing.text(buffer.lines, from: start, to: end)
        let outcome = apply(from: start, to: end, text: "", isComposed: true)
        self.marked = nil
        return (text, start, outcome)
    }

    // MARK: Writing

    /// The file's new bytes. Nil while something is being composed (it is not part of the file yet),
    /// or if the text cannot be put in the file's encoding.
    func encoded() -> Data? {
        guard marked == nil else { return nil }
        if let merge = document.threeWay?.merge {
            // A conflict that is still open is in the file as git wrote it.
            let file = merge.file(buffer.lines, crlf: crlf)
            return TextCodec.encode(file.lines, format: format, crlf: file.crlf)
        }
        return TextCodec.encode(buffer.lines, format: format, crlf: crlf)
    }

    /// `data` is now what the file holds and what is on screen.
    func didWrite(_ data: Data) {
        diskFingerprint = TextCodec.fingerprint(data)
        if diskChecksum != nil { diskChecksum = TextCodec.posixChecksum(data) }
        savedVersion = version
    }

    /// Typing was undone back to what the file holds: nothing to write after all.
    func markSaved() { savedVersion = version }

    // MARK: Writing on another computer (#13)

    /// Read there just now: what the file holds, whatever was written before.
    private func foundOnDisk(_ data: Data) {
        guard diskChecksum != nil else { return }
        confirmed = (TextCodec.fingerprint(data), TextCodec.posixChecksum(data))
    }

    /// A write of `data` is sent, and from now on the text counts as written. Returns what the file must hold for
    /// it to go ahead, the write's number, and the typing as it was, in case the write fails once the text is
    /// off screen.
    func beginRemoteWrite(_ data: Data) -> (expected: String, number: Int, unsaved: Unsaved?) {
        let expected = diskChecksum ?? TextCodec.posixChecksum(Data())
        let typing = unsaved
        didWrite(data)
        remoteWritesSent += 1
        return (expected, remoteWritesSent, typing)
    }

    /// The write of `data` went through.
    func remoteWriteConfirmed(_ data: Data) {
        confirmed = (TextCodec.fingerprint(data), TextCodec.posixChecksum(data))
    }

    /// The writes sent did not go through: the file holds what it was last known to, and the text is unsaved again.
    func remoteWritesFailed() {
        if let confirmed {
            diskFingerprint = confirmed.fingerprint
            diskChecksum = confirmed.checksum
        }
        savedVersion = -1
    }

    // MARK: Offsets for the input method

    /// The whole text as one string of UTF-16 units, lines joined by single line breaks.
    func offset(of position: TextPosition) -> Int {
        let p = TextEditing.clamp(position, in: buffer.lines)
        return lineStart(p.row) + p.column
    }

    func position(ofOffset offset: Int) -> TextPosition {
        let lines = buffer.lines
        guard !lines.isEmpty else { return TextPosition(row: 0, column: 0) }
        let target = max(0, offset)
        while validStarts < lines.count, lineStart(validStarts - 1) <= target { _ = lineStart(validStarts) }
        var lo = 0, hi = validStarts - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if lineStarts[mid] <= target { lo = mid } else { hi = mid - 1 }
        }
        return TextPosition(row: lo, column: min(target - lineStarts[lo], lines[lo].utf16.count))
    }

    var totalLength: Int {
        let last = buffer.lines.count - 1
        return lineStart(last) + buffer.lines[last].utf16.count
    }

    private func lineStart(_ row: Int) -> Int {
        let lines = buffer.lines
        let row = min(max(0, row), lines.count - 1)
        while validStarts <= row {
            let previous = validStarts - 1
            let start = lineStarts[previous] + lines[previous].utf16.count + 1
            if validStarts < lineStarts.count { lineStarts[validStarts] = start } else { lineStarts.append(start) }
            validStarts += 1
        }
        return lineStarts[row]
    }

    // MARK: Plumbing

    private static var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    /// Changes the text without recording it, keeping everything that follows from the text in step:
    /// colours, line endings, the diff's hunks (moved until the real diff is back), the offsets.
    private func apply(from: TextPosition, to: TextPosition, text: String, isComposed: Bool = false) -> Outcome {
        // Texts compared with each other have no differences worth moving along until both are there.
        let nothingToMove = isLooseText && document.hasBlankSide
        let result = buffer.replace(from: from, to: to, with: text)
        let raw = result.raw
        if crlf != nil, raw.start + raw.removed <= crlf!.count {
            // The last rewritten line keeps the ending it had; lines added in between get the file's usual one.
            let last = crlf![raw.start + raw.removed - 1]
            let added = [Bool](repeating: format.newline == "\r\n", count: raw.inserted - 1)
            crlf!.replaceSubrange(raw.start..<(raw.start + raw.removed), with: added + [last])
        }
        var recoloured = raw.start..<(raw.start + raw.inserted)
        if buffer.states != nil, buffer.spans.count == buffer.lines.count {
            let range = Highlighter.rehighlight(buffer.lines, language: language ?? document.language, from: raw.start, count: raw.inserted,
                                                spans: &buffer.spans, states: &buffer.states!)
            recoloured = min(recoloured.lowerBound, range.lowerBound)..<max(recoloured.upperBound, range.upperBound)
        }
        if nothingToMove || (isLooseText && document.hasBlankSide) {
            document.setHunks([])
        } else if side == .left {
            // The same, seen from the other side.
            document.setHunks(TextEditing.adjust(document.hunks.map(\.mirrored), for: result.change).map(\.mirrored))
        } else if !document.isPlainFile {
            document.followEdit(result.change, isComposed: isComposed)
        }
        version += 1
        validStarts = min(validStarts, raw.start + 1)
        return Outcome(raw: raw, change: result.change, recoloured: recoloured, end: result.end)
    }

    private func record(_ merge: ThreeWayMerge?, _ change: Change, kind: Kind, before: Selection, after: Selection) {
        let now = Self.now
        if groupOpen, kind != .other, var last = undoStack.last, last.kind == kind, now - last.time < 4,
           let previous = last.changes.last, continues(previous, change, kind) {
            last.changes.append(change)
            last.selectionAfter = after
            last.time = now
            undoStack[undoStack.count - 1] = last
            redoStack.removeAll()
            hasEdits = true
        } else {
            push(Group(changes: [change], kind: kind, selectionBefore: before, selectionAfter: after, time: now, merge: merge))
        }
        groupOpen = kind != .other
    }

    private func push(_ group: Group) {
        undoStack.append(group)
        if undoStack.count > Self.undoLimit { undoStack.removeFirst() }
        redoStack.removeAll()
        hasEdits = true
    }

    /// Typing goes on where the last keystroke left the caret; deleting backwards ends where the last deletion
    /// began, deleting forwards begins where it began.
    private func continues(_ previous: Change, _ next: Change, _ kind: Kind) -> Bool {
        switch kind {
        case .typing: return next.removed.isEmpty && next.from == previous.insertedEnd && !next.inserted.contains("\n")
        case .deleting: return next.inserted.isEmpty && (next.removedEnd == previous.from || next.from == previous.from)
        case .other: return false
        }
    }
}
