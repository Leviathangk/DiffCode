import AppKit

/// Compare Text (#135): two texts of the user's own on the two sides, both of them edited as a file is, and the diff
/// following. No file, no repository: nothing here is saved.
extension ViewerModel {
    /// What the viewer knows of the two texts besides the text.
    @MainActor
    final class Texts {
        /// The session of each side; exchanged, a text keeps its own.
        let sessions: [EditorSession]
        /// The file a side was read from, and how many steps there were to undo once it was: taken back, the side goes
        /// by its usual title again.
        fileprivate(set) var names: [(name: String, depth: Int)?] = [nil, nil]
        fileprivate(set) var ignoreWhitespace: Bool

        fileprivate init(_ document: DiffDocument, ignoreWhitespace: Bool) {
            sessions = [Side.left, .right].map { EditorSession(looseText: $0, of: document) }
            self.ignoreWhitespace = ignoreWhitespace
        }

        func session(_ side: Side) -> EditorSession { sessions.first { $0.side == side } ?? sessions[0] }
    }

    /// What Clear took away: the texts it emptied, as they were left, and the files they were read from.
    struct ClearedTexts {
        fileprivate var texts: [(session: EditorSession, version: Int, name: (name: String, depth: Int)?)] = []
    }

    var comparesTexts: Bool { texts != nil }

    /// Shows two empty texts, compared with each other as they are filled.
    func compareTexts() {
        clear()
        let doc = TextComparison.document()
        texts = Texts(doc, ignoreWhitespace: settings.ignoreWhitespace)
        document = doc
        nameTexts()
        guard let container else { return }
        container.show(doc, mode: canvasMode, preserveScroll: false)
        editTexts(in: container.canvas)
    }

    /// Hands the canvas both texts to edit.
    func editTexts(in canvas: CodeCanvasView) {
        guard let texts else { return }
        canvas.placeholder = L("Paste or type, or drop a text file here", "在这里粘贴或输入，也可以拖入文本文件")
        canvas.editBothSides(texts.session(.left), texts.session(.right))
    }

    /// A side was typed into, or its text replaced.
    func textsEdited() {
        guard let texts, let doc = document else { return }
        for side in [Side.left, .right] {
            if let read = texts.names[side.rawValue], texts.session(side).undoDepth < read.depth { texts.names[side.rawValue] = nil }
        }
        nameTexts()
        if hunkCount != doc.hunks.count { hunkCount = doc.hunks.count }
        if let focused = focusedHunk, focused >= hunkCount { focusedHunk = nil }
        scheduleDiff()
    }

    private func nameTexts() {
        guard let texts, let doc = document else { return }
        let titles = [Side.left, .right].map { side -> String in
            if let read = texts.names[side.rawValue], !doc.buffer(side).isBlank { return read.name }
            return TextComparison.defaultTitle(side)
        }
        (doc.leftTitle, doc.rightTitle) = (titles[0], titles[1])
        if textTitles != titles { textTitles = titles }
        let filled = !doc.left.isBlank || !doc.right.isBlank
        if hasTexts != filled { hasTexts = filled }
        // With nothing on one side there is nothing to say of the two.
        if doc.hasBlankSide, doc.note != nil {
            doc.note = nil
            diffRevision += 1
        }
    }

    /// Compares the texts as they are now, away from the main thread; typed into meanwhile, the answer is let go (the
    /// typing asked again).
    func rediffTexts() {
        diffTimer?.invalidate()
        diffTimer = nil
        guard let texts, let doc = document else { return }
        // Not what an input method is still composing.
        guard texts.sessions.allSatisfy({ $0.marked == nil }) else { return scheduleDiff() }
        let versions = texts.sessions.map(\.version)
        let left = doc.left.lines, right = doc.right.lines, ignoreWhitespace = texts.ignoreWhitespace
        diffTask?.cancel()
        diffTask = Task { @MainActor [weak self] in
            let found = await TextComparison.compare(left: left, right: right, ignoreWhitespace: ignoreWhitespace)
            guard let self, !Task.isCancelled, let texts = self.texts, texts.sessions.map(\.version) == versions, let found else { return }
            self.container?.canvas.hunksDidChange { doc.setHunks(found.hunks) }
            doc.note = found.note
            if self.hunkCount != doc.hunks.count { self.hunkCount = doc.hunks.count }
            if let focused = self.focusedHunk, focused >= doc.hunks.count {
                self.focusedHunk = nil
                self.container?.canvas.focusedHunk = nil
            }
            self.diffRevision += 1
            if self.findVisible, !self.findQuery.isEmpty { self.runFind(reveal: false) }
        }
    }

    func ignoreWhitespaceInTexts(_ ignore: Bool) {
        guard let texts, texts.ignoreWhitespace != ignore else { return }
        texts.ignoreWhitespace = ignore
        rediffTexts()
    }

    /// Puts a file's text on a side, coloured as what its name says it is. ⌘Z there takes it back.
    func putText(_ file: TextComparison.FileText, on side: Side) {
        guard let texts, let canvas = container?.canvas else { return }
        canvas.replaceSide(side, with: file.text, language: file.language)
        texts.names[side.rawValue] = (file.name, texts.session(side).undoDepth)
        textsEdited()
    }

    /// Exchanges the two sides; again puts them back.
    func swapTexts() {
        guard let texts, let canvas = container?.canvas else { return }
        canvas.commitComposition()
        texts.names.swapAt(0, 1)
        canvas.swapSides()
        nameTexts()
        rediffTexts()
        if findVisible { runFind(reveal: false) }
    }

    /// Empties both sides. Returns what `restoreTexts` needs to bring them back, unless there was nothing in them.
    func clearTexts() -> ClearedTexts? {
        guard let texts, let doc = document, let canvas = container?.canvas else { return nil }
        var cleared = ClearedTexts()
        for side in [Side.right, .left] where !doc.buffer(side).isBlank {
            let session = texts.session(side), name = texts.names[side.rawValue]
            canvas.replaceSide(side, with: "")
            texts.names[side.rawValue] = nil
            cleared.texts.append((session, session.version, name))
        }
        guard !cleared.texts.isEmpty else { return nil }
        canvas.takeSide(.left)
        textsEdited()
        return cleared
    }

    /// Brings back what `clearTexts` took away, in each text that was not typed into since.
    func restoreTexts(_ cleared: ClearedTexts) {
        guard let texts, let canvas = container?.canvas else { return }
        for (session, version, name) in cleared.texts where session.version == version {
            canvas.takeSide(session.side)
            canvas.undoTyping()
            texts.names[session.side.rawValue] = name
        }
        textsEdited()
    }

    /// F7 at the last difference: the first press says so, a second goes on from the first one.
    func stepRoundTexts(_ delta: Int) {
        guard hunkCount > 0 else {
            onToast?(document?.note ?? L("No differences", "没有差异"))
            return
        }
        if let armed, armed.delta == delta, Date().timeIntervalSince(armed.at) < 3 {
            self.armed = nil
            focus(hunk: delta > 0 ? 0 : hunkCount - 1)
        } else {
            armed = (delta, Date())
            onToast?(delta > 0
                ? L("Last difference · press F7 again to start over", "已是最后一处差异 · 再按 F7 回到第一处")
                : L("First difference · press ⇧F7 again for the last one", "已是第一处差异 · 再按 ⇧F7 跳到最后一处"))
        }
    }
}
