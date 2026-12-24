import AppKit

/// Editing the file on screen: starting and ending the editing session, writing the text back, keeping the
/// diff current while it changes, and never losing typing to a file that changed underneath.
extension ViewerModel {
    /// Idle time after the last keystroke before the text is written.
    static var saveDelay: TimeInterval = 1.0
    /// Idle time before the diff is worked out again (by git, on the exact bytes that would be written).
    static let diffDelay: TimeInterval = 0.15
    private static let historyLimit = 8

    // MARK: Session

    /// Starts editing a freshly loaded document if its right side can be edited, with the caret where it was
    /// and the history the same text had, if it was edited before.
    func beginEditing(_ doc: DiffDocument, caret: EditorSession.Selection?) {
        let reason = doc.editing?.readOnlyReason
        if readOnlyReason != reason { readOnlyReason = reason }
        guard let request, let canvas = container?.canvas else { return }
        let key = Self.historyKey(request.root, request.path)
        let steps = Self.historyKey(request.root, request.path, threeWay: doc.threeWay != nil)
        guard let session = EditorSession(document: doc, root: request.root, path: request.path,
                                          ignoreWhitespace: request.ignoreWhitespace) else {
            if let reason, unsavedTexts.contains(where: { $0.key == key }) {
                onToast?(L("Your unsaved changes to this file are still kept, but it cannot be edited now: \(reason)",
                           "这个文件没保存成功的修改还暂存着，但它现在不能编辑：\(reason)"))
            }
            return
        }
        if let index = histories.lastIndex(where: { $0.key == steps }) {
            session.adopt(histories[index].history)
            histories.remove(at: index)
        }
        editor = session
        canvas.editor = session
        // The keyboard stays where it is: with the incoming version of three panes, when that was read.
        if let caret { canvas.setSelection(caret, takesKeyboard: false) }
        if let index = unsavedTexts.lastIndex(where: { $0.key == key }) {
            // Typed in two panes, or in three over another merge: it comes back in two, git's markers and all.
            if doc.threeWay != nil, !unsavedTexts[index].unsaved.fits(doc) {
                unsavedTexts[index].unsaved = unsavedTexts[index].unsaved.asInFile
                return reload()
            }
            let entry = unsavedTexts.remove(at: index)
            resume(entry.unsaved, in: session, canvas: canvas, announce: entry.announced)
        }
    }

    /// Typing that could not be written comes back (when the file is opened again, or read again), and is written
    /// as soon as it can be.
    private func resume(_ unsaved: EditorSession.Unsaved, in session: EditorSession, canvas: CodeCanvasView, announce: Bool) {
        let caret = canvas.editSelection ?? (TextPosition(row: 0, column: 0), TextPosition(row: 0, column: 0))
        var changedSince = false
        canvas.performEdit(anchorLine: caret.head.row) {
            let result = session.resume(unsaved, selection: caret)
            changedSince = result.changedSince
            return result.outcomes
        }
        canvas.setSelection(caret, takesKeyboard: false)
        canvasDidEdit(canvas)
        if changedSince, keepsTyping {
            onToast?(L("Changed by another program · its version is loaded; ⌘Z brings yours back",
                       "文件被其他程序改了，已载入新版本；⌘Z 找回你的修改"))
        } else if changedSince {
            onToast?(L("Changed by another program after your changes could not be saved · its version is loaded; ⌘Z brings yours back",
                       "修改没保存成功之后，文件被其他程序改了，已载入新版本；⌘Z 找回你的修改"))
        } else if announce {
            onToast?(L("Your unsaved changes are back · saving again", "没保存成功的修改已恢复，正在重新保存"))
        }
    }

    /// Lets go of the session, keeping its history for when the file is opened again.
    func endEditing() {
        saveTimer?.invalidate()
        saveTimer = nil
        diffTimer?.invalidate()
        diffTimer = nil
        diffTask?.cancel()
        diffTask = nil
        if let editor {
            markdownView?.textView.commitComposition()
            container?.canvas.commitComposition()
            let key = Self.historyKey(editor.root, editor.path)
            if let history = editor.history {
                let steps = Self.historyKey(editor.root, editor.path, threeWay: editor.document.threeWay != nil)
                histories.removeAll { $0.key == steps }
                histories.append((steps, history))
                if histories.count > Self.historyLimit { histories.removeFirst(histories.count - Self.historyLimit) }
            } else if let unsaved = editor.unsaved {
                // Writing it failed (what went wrong was shown): it is kept, not thrown away with the session.
                let name = (editor.path as NSString).lastPathComponent
                let leaving = request.map { $0.root != editor.root || $0.path != editor.path } ?? true
                unsavedTexts.removeAll { $0.key == key }
                unsavedTexts.append((key, name, unsaved, leaving))
                if leaving {
                    onToast?(L("Changes to \(name) could not be saved · they are kept and come back when you open it again",
                               "“\(name)”的修改没能保存，已暂存；再次打开它时会恢复"))
                }
            }
        }
        editor = nil
        container?.canvas.editor = nil
        if isDirty { isDirty = false }
    }

    /// `threeWay`: the steps taken in a file while it showed in three panes (#178), which are none of its text in two.
    static func historyKey(_ root: URL, _ path: String, threeWay: Bool = false) -> String {
        root.projectKey + "\u{0}" + path + (threeWay ? "\u{0}3" : "")
    }

    /// Whether the viewer is editing `path` of the repository at `root` and has changed it since it was opened.
    func isEditing(root: URL, path: String) -> Bool {
        guard let editor, editor.hasEdits, let request else { return false }
        return request.root == root && request.path == path
    }

    var canEdit: Bool { editor != nil }

    private func updateDirty() {
        let dirty = editor?.isDirty ?? false
        if dirty != isDirty { isDirty = dirty }
    }

    // MARK: Canvas

    func canvasDidEdit(_ canvas: CodeCanvasView) {
        if texts == nil { onEdit?() }
        textDidChange()
    }

    func canvasDidDropComposition(_ canvas: CodeCanvasView) { textDidChange() }

    private func textDidChange() {
        if texts != nil { return textsEdited() }
        syncMarkdown(takingCaret: true)
        updateDirty()
        refreshConflicts()
        if hunkCount != differenceCount { hunkCount = differenceCount }
        if let focused = focusedHunk, focused >= hunkCount { focusedHunk = nil }
        scheduleSave()
        scheduleDiff()
    }

    // MARK: Writing

    /// Writes the text after a pause in the typing (not while an input method is still composing).
    func scheduleSave() {
        saveTimer?.invalidate()
        let timer = Timer(timeInterval: Self.saveDelay, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let editor = self.editor else { return }
                if editor.marked != nil || self.markdownView?.textView.isComposing == true { self.scheduleSave(); return }
                self.saveEdits()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        saveTimer = timer
    }

    /// ⌘S: writes now.
    func saveNow() {
        guard editor != nil else {
            if let reason = readOnlyReason { onToast?(reason) }
            return
        }
        saveEdits()
    }

    /// Writes the text on screen to the file, if anything in it is not written yet. Returns false when it could
    /// not be written (what happened is shown), true when it was written or there was nothing to write.
    ///
    /// The file must still hold what was last read or written here; if something else changed it, its version
    /// comes in instead, and ⌘Z brings back what was typed. Written in place, so the file keeps its permissions
    /// and whatever watches it sees an edit.
    @discardableResult
    func saveEdits() -> Bool {
        saveTimer?.invalidate()
        saveTimer = nil
        guard let editor, let request else { return true }
        markdownView?.textView.commitComposition()
        container?.canvas.commitComposition()
        guard editor.isDirty else { return true }
        guard let data = editor.encoded() else {
            onToast?(L("Not saved: the text cannot be written in the file's encoding", "没有保存：内容无法用文件原来的编码写入"))
            return false
        }
        let fingerprint = TextCodec.fingerprint(data)
        if fingerprint == editor.diskFingerprint {
            // Typed and undone back to what the file holds.
            editor.markSaved()
            updateDirty()
            if annotating { scheduleAnnotations() }
            return true
        }
        if editor.root.isSSH {
            saveRemotely(data, editor: editor, request: request)
            return true
        }
        guard let current = Self.readFile(editor.url) else {
            onToast?(L("Not saved: the file is gone", "没有保存：文件已经不在了"))
            return false
        }
        guard TextCodec.fingerprint(current) == editor.diskFingerprint else {
            takeDiskVersion(current)
            return false
        }
        do {
            let handle = try FileHandle(forWritingTo: editor.url)
            defer { try? handle.close() }
            // New bytes over the old, then cut to length: at no moment is the file empty.
            try handle.write(contentsOf: data)
            try handle.truncate(atOffset: UInt64(data.count))
            try handle.synchronize()
        } catch {
            onToast?(L("Not saved: \(error.localizedDescription)", "保存失败：\(error.localizedDescription)"))
            return false
        }
        editor.didWrite(data)
        // Its new date is this save's, not news to reload for.
        signature = Self.signature(for: request, base: loadedStamp)
        updateDirty()
        onFileWritten?(request.root)
        // Who changed what is worked out again from the file as written.
        if annotating { scheduleAnnotations() }
        return true
    }

    /// Writing to another computer (#13) without making the window wait: the text counts as written at once, and
    /// whatever is asked of that computer next waits for the write. The checks a save here makes are made there,
    /// in the same command: if the file no longer holds what was last read or written, nothing is written and its
    /// version comes back, to replace the text as a step ⌘Z takes back.
    private func saveRemotely(_ data: Data, editor: EditorSession, request: DiffRequest) {
        let (expected, number, typing) = editor.beginRemoteWrite(data)
        let write = HostFiles.startWrite(data, to: editor.url, expecting: .checksum(expected))
        let name = (editor.path as NSString).lastPathComponent
        remoteWritesOnTheirWay.append(name)
        signature = Self.signature(for: request, base: loadedStamp)
        updateDirty()
        onFileWritten?(request.root)
        if annotating { scheduleAnnotations() }
        Task { @MainActor [weak self] in
            let outcome = await write.value
            if case .written = outcome { editor.remoteWriteConfirmed(data) }
            guard let self else { return }
            if let index = self.remoteWritesOnTheirWay.firstIndex(of: name) { self.remoteWritesOnTheirWay.remove(at: index) }
            // A later write is on its way, made over this one: its answer is the one that tells.
            guard outcome != .written, number == editor.remoteWritesSent else { return }
            self.remoteWriteFailed(outcome, editor: editor, typing: typing, name: name)
        }
    }

    private func remoteWriteFailed(_ outcome: HostFiles.WriteOutcome, editor: EditorSession, typing: EditorSession.Unsaved?, name: String) {
        let confirmed = editor.confirmed
        editor.remoteWritesFailed()
        remoteWritesRefused.append(name)
        guard self.editor === editor else {
            // The file is off screen by now: the typing is kept, for when it is opened again.
            guard let typing else { return }
            let key = Self.historyKey(editor.root, editor.path)
            histories.removeAll { $0.key == Self.historyKey(editor.root, editor.path, threeWay: editor.document.threeWay != nil) }
            unsavedTexts.removeAll { $0.key == key }
            unsavedTexts.append((key, name, confirmed.map { typing.over($0.fingerprint) } ?? typing, true))
            onToast?(L("Changes to \(name) could not be saved · they are kept and come back when you open it again",
                       "“\(name)”的修改没能保存，已暂存；再次打开它时会恢复"))
            return
        }
        updateDirty()
        switch outcome {
        case .changed(let current) where TextCodec.fingerprint(current) != confirmed?.fingerprint:
            // Changed there by something else meanwhile.
            takeDiskVersion(current)
        case .changed:
            // Still what it was: an earlier write did not go through. This one is sent again.
            scheduleSave()
        case .gone:
            onToast?(L("Not saved: the file is gone", "没有保存：文件已经不在了"))
        case .failed(let message):
            onToast?(L("Not saved: \(message)", "保存失败：\(message)"))
        case .written:
            break
        }
    }

    /// Waits for the writes to other computers still on their way, `timeout` seconds at most. Returns whether all
    /// were answered.
    func waitForRemoteWrites(timeout: TimeInterval) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !remoteWritesOnTheirWay.isEmpty, Date() < deadline {
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return remoteWritesOnTheirWay.isEmpty
    }

    /// The file changed underneath unsaved typing: its version replaces the text, as a step ⌘Z takes back.
    func takeDiskVersion(_ data: Data) {
        guard let editor, let canvas = container?.canvas else { return }
        if threeWay != nil { return reloadKeepingTyping() }
        guard data.count <= TextEditing.maxEditableBytes, let text = TextCodec.decodeForEditing(data),
              !text.lines.contains(where: { $0.utf8.count > TextEditing.maxLineBytes }) else {
            // It became something that cannot be edited here; show it as it is now.
            editor.markSaved()
            onToast?(L("The file was changed by another program and can no longer be edited here", "文件被其他程序改成了无法在这里编辑的内容"))
            reload()
            return
        }
        canvas.commitComposition()
        let caret = canvas.editSelection ?? (TextPosition(row: 0, column: 0), TextPosition(row: 0, column: 0))
        canvas.performEdit(anchorLine: caret.head.row) { [editor.takeDiskVersion(text, data: data, selection: caret)] }
        canvas.setSelection(caret)
        syncMarkdown()
        updateDirty()
        if let doc = document, hunkCount != doc.hunks.count { hunkCount = doc.hunks.count }
        scheduleDiff()
        onToast?(L("Changed by another program · its version is loaded; ⌘Z brings yours back",
                   "文件被其他程序改了，已载入新版本；⌘Z 找回你的修改"))
    }

    static func readFile(_ url: URL) -> Data? {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory), !isDirectory.boolValue else { return nil }
        return try? Data(contentsOf: url)
    }

    /// Saves when the window loses the keyboard or the app goes to the background, as the IDE does.
    func observeFocusChanges() {
        guard observers.isEmpty else { return }
        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: NSApplication.didResignActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { _ = self?.saveEdits() }
        })
        observers.append(center.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: .main) { [weak self] note in
            let window = note.object as? NSWindow
            MainActor.assumeIsolated {
                guard let self, let window, window === self.container?.window else { return }
                self.saveEdits()
            }
        })
    }

    // MARK: Keeping the diff current

    /// Works the diff out again after a pause in the typing. Until then the changes are moved along by the edits.
    func scheduleDiff() {
        diffTimer?.invalidate()
        let timer = Timer(timeInterval: Self.diffDelay, repeats: false) { [weak self] _ in MainActor.assumeIsolated { self?.rediff() } }
        RunLoop.main.add(timer, forMode: .common)
        diffTimer = timer
    }

    private func rediff() {
        if texts != nil { return rediffTexts() }
        guard let editor, let doc = document, doc === editor.document, !doc.isPlainFile else { return }
        if editor.marked != nil {
            scheduleDiff()
            return
        }
        if let threeWay = doc.threeWay { return compareAgain(threeWay, in: doc, editor) }
        guard let data = editor.encoded() else { return }
        let version = editor.version
        let base = editor.base
        let ignoreWhitespace = editor.ignoreWhitespace
        diffTask?.cancel()
        diffTask = Task { @MainActor [weak self] in
            var computed: [Hunk]?
            if base != nil { computed = await DiffLoader.computeHunks(old: base, new: data, ignoreWhitespace: ignoreWhitespace) }
            guard let self, !Task.isCancelled, let editor = self.editor, editor.version == version, editor.document === doc else { return }
            var hunks: [Hunk]
            if base == nil {
                // A new file: every line is added; an empty one has nothing to show.
                hunks = data.isEmpty ? [] : [Hunk(leftStart: 0, leftCount: 0, rightStart: 0, rightCount: doc.right.lines.count)]
            } else if let computed {
                hunks = computed
            } else {
                return
            }
            DiffLoader.addInlineHighlights(&hunks, left: doc.left.lines, right: doc.right.lines, ignoreWhitespace: ignoreWhitespace)
            self.container?.canvas.hunksDidChange { doc.setHunks(hunks) }
            doc.note = DiffLoader.note(hunks: doc.hunks, old: base, new: data, ignoreWhitespace: ignoreWhitespace)
            if self.hunkCount != doc.hunks.count { self.hunkCount = doc.hunks.count }
            if let focused = self.focusedHunk, focused >= doc.hunks.count {
                self.focusedHunk = nil
                self.container?.canvas.focusedHunk = nil
            }
            self.diffRevision += 1
            self.syncMarkdown()
            self.onDocumentChanged?()
            if self.findVisible, !self.findQuery.isEmpty { self.runFind(reveal: false) }
        }
    }

    // MARK: Three panes (#178)

    /// Whether a file asked for shows in three panes: one in conflict, while that is what the user wants and there is room
    /// for them. One on screen stays as it is, however narrow the view becomes.
    func showsThreePanes(_ request: DiffRequest) -> Bool {
        guard request.kind == .conflicted, case .worktree = request.source else { return false }
        if let typed = unsavedTexts.last(where: { $0.key == Self.historyKey(request.root, request.path) }) { return typed.unsaved.isThreeWay }
        if let asked = panesAskedFor, asked.key == Self.historyKey(request.root, request.path) { return asked.three }
        if let shown = documentRequest, shown.root == request.root, shown.path == request.path, shown.kind == .conflicted,
           let document, !document.isUnread { return document.threeWay != nil }
        return settings.threePaneMerge && container?.fitsThreePanes ?? true
    }

    /// Whether the file in conflict on screen can be switched between three panes and two: texts, and one to type in.
    var offersThreePanes: Bool {
        guard let request, request.kind == .conflicted, case .worktree = request.source else { return false }
        return threeWay != nil || editor != nil
    }

    /// Both comparisons of a file in three panes, made again for the result as it reads now.
    private func compareAgain(_ threeWay: ThreeWayText, in doc: DiffDocument, _ editor: EditorSession) {
        let version = editor.version, result = doc.right.lines, versions = threeWay.versions, merge = threeWay.merge
        diffTask?.cancel()
        diffTask = Task { @MainActor [weak self] in
            let changes = await ThreeWayText.changes(versions, result: result, merge: merge)
            guard let self, !Task.isCancelled, let changes, let editor = self.editor, editor.version == version, editor.document === doc
            else { return }
            self.container?.canvas.hunksDidChange { threeWay.place(changes, in: doc) }
            if self.hunkCount != self.differenceCount { self.hunkCount = self.differenceCount }
            self.diffRevision += 1
            self.onDocumentChanged?()
            if self.findVisible, !self.findQuery.isEmpty { self.runFind(reveal: false) }
        }
    }

    /// A button beside a conflict: a side's lines go into the result, in the place of what is there, or below the other
    /// side's when those are in it already; or they stay out of it. One step of ⌘Z, and the file is written at once.
    func answerConflict(_ index: Int, _ side: ConflictSide, take: Bool) {
        answerConflicts([index], side, take: take)
    }

    /// The same for every conflict still open, as one step.
    func answerOpenConflicts(_ side: ConflictSide) {
        // What is being composed in one of them is typed by this, and it is not open any more.
        container?.canvas.commitComposition()
        guard let merge = threeWay?.merge else { return }
        answerConflicts(merge.conflicts.indices.filter { merge.conflicts[$0].isOpen }, side, take: true)
    }

    private func answerConflicts(_ indices: [Int], _ side: ConflictSide, take: Bool) {
        guard let editor, let canvas = container?.canvas, let doc = document, doc === editor.document, let threeWay = doc.threeWay else { return }
        canvas.commitComposition()
        let before = threeWay.merge
        guard let decision = threeWay.decide(indices, side, take: take, result: doc.right.lines) else { return }
        let caret = TextPosition(row: decision.row, column: 0)
        if decision.edits.isEmpty {
            // The lines are what was there, or stay out: only what the file has between its markers may be another now.
            editor.decided(from: before, selection: canvas.editSelection ?? (caret, caret))
            canvas.setCaret(caret)
        } else {
            canvas.applyCommandEdits(decision.edits, caret: caret)
        }
        canvas.hunksDidChange { threeWay.restore(decision.merge, in: doc) }
        if let endsLine = decision.endsLine { editor.setFinalNewline(endsLine) }
        updateDirty()
        refreshConflicts()
        scheduleDiff()
        saveEdits()
    }

    // MARK: Conflicts

    /// A file git is merging, shown against one of its versions: its conflict markers get buttons. One that was
    /// `git add`ed with them still in it is resolved as far as git knows; until the merge is done they count all the
    /// same (D#156).
    var showsConflicts: Bool {
        guard let request, case .worktree = request.source else { return false }
        return request.kind == .conflicted || (isMerging && request.isAgainstHead && conflictCount > 0)
    }

    /// A staged file (#35) with conflict markers in it, during a merge: they can be resolved once it is unstaged.
    var showsStagedConflicts: Bool { isMerging && conflictCount > 0 && request?.isStaged == true }

    /// Finds the conflicts in the text on screen again (after it loaded, or was edited, or a merge began or ended).
    func refreshConflicts() {
        if let threeWay {
            // They are not in the text here, and what was decided about them may be all that changed.
            let count = threeWay.merge.openCount
            if conflictCount != count { conflictCount = count }
            container?.canvas.conflicts = []
            container?.canvas.showsRevertButtons = false
            container?.canvas.mergeChanged()
            return
        }
        var blocks: [ConflictBlock] = []
        if let request, let document, !document.isPlainFile, case .text = document.content {
            var looks = isMerging && (request.isAgainstHead || request.isStaged)
            if request.kind == .conflicted, case .worktree = request.source { looks = true }
            if looks { blocks = ConflictBlock.find(in: document.right.lines) }
        }
        if conflictCount != blocks.count { conflictCount = blocks.count }
        container?.canvas.conflicts = showsConflicts ? blocks : []
        container?.canvas.showsRevertButtons = canRevertHunks
    }

    /// Replaces conflict `index` with HEAD's lines, the incoming ones, or both: an edit of the text, which ⌘Z takes back.
    func resolveConflict(_ index: Int, choice: ConflictChoice) {
        guard let editor, let canvas = container?.canvas, let doc = document, doc === editor.document else {
            onToast?(readOnlyReason ?? L("This file cannot be edited here", "这个文件无法在这里编辑"))
            return
        }
        canvas.commitComposition()
        let lines = doc.right.lines
        let blocks = ConflictBlock.find(in: lines)
        guard blocks.indices.contains(index) else { return }
        let block = blocks[index]
        let replacement = block.resolution(choice, in: lines)
        func end(_ row: Int) -> TextPosition { TextPosition(row: row, column: lines[row].utf16.count) }
        let from: TextPosition, to: TextPosition, text: String
        if !replacement.isEmpty {
            (from, to, text) = (TextPosition(row: block.start, column: 0), end(block.end), replacement.joined(separator: "\n"))
        } else if block.end < lines.count - 1 {
            (from, to, text) = (TextPosition(row: block.start, column: 0), TextPosition(row: block.end + 1, column: 0), "")
        } else if block.start > 0 {
            (from, to, text) = (end(block.start - 1), end(block.end), "")
        } else {
            (from, to, text) = (TextPosition(row: 0, column: 0), end(block.end), "")
        }
        canvas.applyCommandEdit(from: from, to: to, text: text, caret: from)
        updateDirty()
        scheduleDiff()
        refreshConflicts()
        saveEdits()
    }

    // MARK: Rolling back a change

    /// Puts change `index` back the way the left side has it, as an edit of the text (⌘Z in the editor takes it
    /// back), and writes the file. Returns false when it could not be done or written.
    func revertHunkInEditor(_ index: Int) -> Bool {
        guard let editor, let canvas = container?.canvas, let doc = document, doc === editor.document,
              doc.hunks.indices.contains(index) else { return false }
        canvas.commitComposition()
        let hunk = doc.hunks[index]
        let right = doc.right.lines
        // With an empty line left that is one of the file's, the change is not all of the other side.
        guard let edit = TextEditing.edit(right, rows: hunk.rightStart..<hunk.rightEnd, to: doc.left.lines[hunk.leftStart..<hunk.leftEnd],
                                          isEmpty: right == [""] && hunk.leftCount == doc.left.lines.count)
        else { return false }
        canvas.applyCommandEdit(from: edit.from, to: edit.to, text: edit.text, caret: edit.from)
        // At the end of the file, whether it ends with a line break is part of the change too.
        if hunk.rightStart + hunk.rightCount >= right.count || hunk.leftStart + hunk.leftCount >= doc.left.lines.count,
           let base = editor.base {
            let final = TextCodec.decodeForEditing(base)?.format.finalNewline ?? (base.last == 0x0A)
            editor.setFinalNewline(final)
        }
        updateDirty()
        scheduleDiff()
        return saveEdits()
    }

    /// Whether the text on screen is, byte for byte, its left side (a change rolled back was the last one).
    var textMatchesBase: Bool {
        guard let editor, let base = editor.base, !editor.isDirty, let data = editor.encoded() else { return false }
        return data == base
    }

    /// The toast's Undo after a change was rolled back in the editor.
    func undoInEditor() {
        guard let canvas = container?.canvas, editor != nil else { return }
        canvas.undoTyping()
        saveEdits()
        focusCanvas()
    }
}
