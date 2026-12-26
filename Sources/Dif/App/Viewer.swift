import AppKit
import Observation

/// Drives the diff/file viewer: loading documents, change navigation, in-file find.
///
/// Documents are pushed to the canvas imperatively rather than through SwiftUI state, so
/// stepping through files never pays for a view-tree diff.
@MainActor
@Observable
final class ViewerModel: CodeCanvasDelegate {
    var request: DiffRequest?
    /// The file on screen is on its own, in a window that shows nothing else (`SingleFile`): no git command asks about it.
    private(set) var isStandalone = false
    var document: DiffDocument?
    /// Where the left side ends in the canvas, side by side (nil otherwise): the titles above the sides follow it.
    var dividerX: CGFloat?
    /// In three panes (#178), where the result ends.
    var incomingX: CGFloat?
    var isLoading = false
    var hunkCount = 0
    var focusedHunk: Int?
    var loadMilliseconds: Double = 0
    /// Conflicts left in the file on screen, when it is one git is merging.
    var conflictCount = 0
    /// How long the last `git blame` took, for the debug hooks.
    @ObservationIgnored var blameMilliseconds: Double = 0

    var findVisible = false
    var findQuery = ""
    var findCount = 0
    var findIndex = 0
    var findFocusToken = 0

    @ObservationIgnored weak var container: CodeScrollContainer?
    /// Called when something gives the viewer the keyboard: hidden, it shows again.
    @ObservationIgnored var onWantsKeyboard: (() -> Void)?
    @ObservationIgnored var settings: Settings!
    @ObservationIgnored var onExit: (() -> Void)?
    @ObservationIgnored var onStepFile: ((Int) -> Bool)?
    /// The path of the file Next (1) or Previous (-1) File would show, nil at that end: named while pulling past an end.
    @ObservationIgnored var onPeekFile: ((Int) -> String?)?
    @ObservationIgnored var onToast: ((String) -> Void)?
    @ObservationIgnored var contextMenuProvider: (() -> NSMenu?)?
    @ObservationIgnored var onRevertHunk: ((Int) -> Void)?
    @ObservationIgnored var onToggleCommitHunk: ((Int) -> Void)?
    /// The document on screen was replaced, cleared or edited (its changes are new), or its request changed.
    @ObservationIgnored var onDocumentChanged: (() -> Void)?

    @ObservationIgnored private var loadTask: Task<Void, Never>?
    /// Asks again for a file that could not be read, and how often that was in vain (#172).
    @ObservationIgnored private var unreadTask: Task<Void, Never>?
    @ObservationIgnored private var unreadTries = 0
    @ObservationIgnored private(set) var pendingLine: Int?
    @ObservationIgnored private var landOnLastHunk = false
    @ObservationIgnored var detachedFromFocus = false
    @ObservationIgnored var armed: (delta: Int, at: Date)?
    @ObservationIgnored var signature: String?
    @ObservationIgnored private var magnification: CGFloat = 0

    // Editing the file on screen (see ViewerEditing.swift). Observed only where the header shows it.
    /// The text on screen has changes that are not in the file yet.
    var isDirty = false
    /// Why the working tree file on screen cannot be edited, when it cannot.
    var readOnlyReason: String?
    /// Moves on whenever the diff of the text being edited is recomputed, so the counts in the header follow.
    var diffRevision = 0
    @ObservationIgnored var editor: EditorSession?
    @ObservationIgnored var saveTimer: Timer?
    @ObservationIgnored var diffTimer: Timer?
    @ObservationIgnored var diffTask: Task<Void, Never>?
    /// Undo histories of files edited earlier, most recent last, so ⌘Z still works after coming back to one.
    @ObservationIgnored var histories: [(key: String, history: EditorSession.History)] = []
    /// Typing that could not be written when its file was left (the disk full, say), kept until the file is opened again.
    /// `announced`: the file was left with them (and told so), rather than read again.
    @ObservationIgnored var unsavedTexts: [(key: String, name: String, unsaved: EditorSession.Unsaved, announced: Bool)] = []
    /// The file changed on disk under typing in three panes (#178): it is read again, and the typing comes back over it as a
    /// step ⌘Z takes back, rather than being written first.
    @ObservationIgnored private(set) var keepsTyping = false
    /// Three panes, or two, were just asked for with the switch over this file, which is being read for it.
    @ObservationIgnored var panesAskedFor: (key: String, three: Bool)?
    /// What the document on screen was loaded for: `request` is the next file's from the moment that is asked for.
    @ObservationIgnored private(set) var documentRequest: DiffRequest?
    /// The base the document on screen was loaded against.
    @ObservationIgnored var loadedStamp: String?
    @ObservationIgnored var onFileWritten: ((URL) -> Void)?
    @ObservationIgnored var observers: [NSObjectProtocol] = []
    /// Removes itself from the notification center along with the viewer.
    @ObservationIgnored private var scrollIntoNextFileObserver: NotificationToken?
    /// Writes to files on other computers (#13) sent and not yet answered, by file name.
    @ObservationIgnored var remoteWritesOnTheirWay: [String] = []
    /// Files whose writes there were answered no, since quitting started waiting for the answers.
    @ObservationIgnored var remoteWritesRefused: [String] = []

    // Annotate (see ViewerAnnotate.swift).
    /// Annotations are on: every file opened shows who last changed each line, until they are turned off.
    var annotating = false
    var isBlaming = false
    /// The commit of the line under the pointer in the Annotate column, and where its card goes.
    var annotationHover: AnnotationHover?
    @ObservationIgnored var blameTask: Task<Void, Never>?
    @ObservationIgnored var blameTimer: Timer?
    /// Width of the last column shown, kept for the next file so its text does not move when its blame arrives.
    @ObservationIgnored var annotationColumns: Int?
    /// A line's commit was clicked in the Annotate column.
    @ObservationIgnored var onOpenAnnotation: ((LineAnnotations.Entry) -> Void)?

    // Markdown shown as it reads (see ViewerMarkdown.swift).
    /// How the Markdown file on screen is shown; nil while what is on screen is not Markdown text.
    var markdownMode: MarkdownMode?
    @ObservationIgnored weak var markdownView: MarkdownView?
    /// The document whose text the rendered view holds.
    @ObservationIgnored weak var markdownDocument: DiffDocument?
    /// The file that text is of: read again, it keeps its caret and its place.
    @ObservationIgnored var markdownFile: (root: URL, path: String)?
    /// One view is being scrolled to where the other is: not a scroll to pass on.
    @ObservationIgnored var isFollowingScroll = false
    /// What was typed in the rendered view is on its way into the text: its caret is already where it belongs.
    @ObservationIgnored var isApplyingMarkdownEdit = false
    /// The rendered view is being given the text as it is now: its caret moves with the text, not by the person.
    @ObservationIgnored var isSyncingMarkdown = false
    /// Where the rendered view is to go once it is there and has its size.
    @ObservationIgnored var pendingMarkdownPlace: MarkdownPlace?
    /// A link of the rendered view leads to a file of the repository (its path from the root).
    @ObservationIgnored var onOpenRepositoryFile: ((String) -> Void)?
    /// The same from a file on its own, whose links may lead anywhere.
    @ObservationIgnored var onOpenLinkedFile: ((URL) -> Void)?
    /// Files are held over the rendered view, or were dropped there, that are the window's to take.
    @ObservationIgnored var onFiles: ((_ over: Bool, _ dropped: [URL]?) -> Void)?
    /// Whether files of the repository at a folder can be run in a terminal, and ▶ clicked in one: its path and its first
    /// line (#121).
    @ObservationIgnored var canRunFiles: ((URL) -> Bool)?
    @ObservationIgnored var onRunFile: ((_ root: URL, _ path: String, _ firstLine: String) -> Void)?
    /// The rendered view's context menu asked for the outline.
    @ObservationIgnored var onShowOutline: (() -> Void)?
    /// Export as HTML or PDF was picked on the Markdown page (#42).
    @ObservationIgnored var onExportMarkdown: ((MarkdownExportFormat) -> Void)?

    // Two texts compared with each other, and no file (see ViewerTexts.swift).
    @ObservationIgnored var texts: Texts?
    /// What the sides are called, and whether anything is written in either: what the window's header shows of them.
    var textTitles = ["", ""]
    var hasTexts = false
    /// What the files on the two sides go by (#174), of a side that is one.
    var comparedFiles: [String] = []
    /// Both sides are files read in, rather than texts typed or pasted.
    var comparesFiles: Bool { comparedFiles.count == 2 }

    // Tabs (#120).
    /// The text on screen was typed in.
    @ObservationIgnored var onEdit: (() -> Void)?
    /// Another file is about to replace `request`, which was scrolled to the place given.
    @ObservationIgnored var onLeave: ((DiffRequest, ViewerPlace) -> Void)?
    /// Where the next document goes back to, rather than its first change: a tab coming back.
    @ObservationIgnored private var pendingPlace: ViewerPlace?

    /// Two texts (#135) are always side by side: that is where they are typed.
    var canvasMode: CodeCanvasView.Mode { settings.unified && texts == nil ? .unified : .sideBySide }

    var isTextDocument: Bool {
        if let doc = document, case .text = doc.content { return true }
        return false
    }

    /// A file in conflict on screen in three panes (#178).
    var threeWay: ThreeWayText? { document?.threeWay }

    /// How many differences the document on screen has to go through.
    var differenceCount: Int { document.map { $0.threeWay?.bands.count ?? $0.hunks.count } ?? 0 }

    /// A text document with two sides to compare (not a file shown on its own), where unchanged code can fold.
    var isDiff: Bool { isTextDocument && document?.isPlainFile == false }

    /// True when single changes of the document can be put back: a local change with both sides present.
    /// Not a file in conflict: its conflicts have buttons of their own, which take a whole conflict at a time.
    var canRevertHunks: Bool {
        guard let request, let doc = document, !isLoading, request.isAgainstHead, case .text = doc.content,
              !doc.isPlainFile, !doc.isSubmodule, !doc.hunks.isEmpty, !showsConflicts else { return false }
        return request.kind == .modified || request.kind == .renamed
    }

    /// Change `index` of the diff on screen as `git diff -U0` writes it (#115), typing not yet written included:
    /// "Copy This Change". Any comparison: a local change, a staged one, a commit's, one with another branch.
    func changeText(_ index: Int) -> String? {
        guard let request, let document, !isLoading, document.threeWay == nil else { return nil }
        let typed = editor.flatMap { $0.document === document ? $0.format.finalNewline : nil }
        return document.changeText(index, request: request, rightFinalNewline: typed)
    }

    /// The file on the right side when ▶ may run it (#121): as the working tree has it, in a project scripts run in. Not a
    /// deleted file, one as a commit or the index has it, or one open on its own.
    private var runnablePath: String? {
        guard let request, request.kind != .deleted, !isStandalone, document?.threeWay == nil, canRunFiles?(request.root) == true
        else { return nil }
        switch request.source {
        case .worktree, .file: return request.path
        case .staged, .commit, .revision, .folders, .turn: return nil
        }
    }

    // MARK: Canvas attachment

    func attach(_ container: CodeScrollContainer) {
        self.container = container
        observeScrollIntoNextFile()
        container.canvas.delegate = self
        container.canvas.codeFont = CodeFont.current(settings)
        container.canvas.wrapsLines = settings.wrapLines
        container.canvas.foldContext = settings.foldContext
        container.canvas.prominentScrollbar = settings.prominentScrollbars
        container.canvas.showsMinimap = settings.showMinimap
        container.canvas.caretStyle = settings.codeCursor
        container.canvas.foldsUnchanged = settings.foldUnchanged
        container.canvas.splitFraction = settings.diffSplit ?? 0.5
        container.onUserScroll = { [weak self] in self?.detachedFromFocus = true }
        container.neighbourFile = { [weak self] delta in self?.onPeekFile?(delta) }
        applyScrollIntoNextFile()
        container.onDividerPlaced = { [weak self] x in
            if let self, self.dividerX != x { self.dividerX = x }
        }
        container.onIncomingPlaced = { [weak self] x in
            if let self, self.incomingX != x { self.incomingX = x }
        }
        container.canvas.runnablePath = runnablePath
        container.show(document, mode: canvasMode, preserveScroll: false)
        container.canvas.showsRevertButtons = canRevertHunks
        container.canvas.editor = editor
        editTexts(in: container.canvas)
        if let doc = document { position(doc) }
        observeFocusChanges()
    }

    // MARK: Loading

    /// Shows `request`. A request that is already on screen is left alone unless a line is given. `place`: where it
    /// was scrolled to when it was left (a tab coming back).
    func open(_ request: DiffRequest, line: Int? = nil, preserveScroll: Bool = false, place: ViewerPlace? = nil) {
        if request == self.request {
            // It could not be read (#172): asked for again, it is read again.
            if isUnread { return load(request, line: line, preserveScroll: preserveScroll) }
            if let line, document != nil, !isLoading { reveal(line: line) } else if line != nil { pendingLine = line }
            return
        }
        isStandalone = false
        // Resolved, or in conflict again: three panes give way to two, or two to three (#178).
        let changesPanes = (self.request?.kind == .conflicted) != (request.kind == .conflicted) && (threeWay != nil || showsThreePanes(request))
        if let current = self.request, let editor, editor.hasEdits, !isLoading, !changesPanes,
           current.root == request.root, current.path == request.path {
            // The file being edited, asked for again because the typing changed its status: it left the list,
            // or came back. The text on screen is still right, and reloading it would only make it jump.
            if case .worktree(let a) = current.source, case .worktree(let b) = request.source, a == b, current.oldPath == request.oldPath,
               current.ignoreWhitespace == request.ignoreWhitespace {
                self.request = request
                documentRequest = request
                container?.canvas.showsRevertButtons = canRevertHunks
                onDocumentChanged?()
            }
            if current.source == .file || request.source == .file || self.request == request {
                if let line { reveal(line: line) }
                reloadIfStale(base: baseStamp)
                return
            }
        }
        load(request, line: line, preserveScroll: preserveScroll, place: line == nil && !preserveScroll ? place : nil)
    }

    /// Shows a file on its own; see `isStandalone`.
    func openStandalone(_ request: DiffRequest) {
        open(request)
        isStandalone = true
    }

    /// What was asked for could not be read (#172), and says so in the place of the file.
    private var isUnread: Bool { !isLoading && document?.isUnread == true }

    func reload() {
        guard let request else { return }
        load(request, line: nil, preserveScroll: true)
    }

    /// The switch over a file in conflict: three panes or two (#178), here and for every file from now on. The place in the
    /// file stays in view.
    func setThreePanes(_ on: Bool) {
        settings.threePaneMerge = on
        settings.save()
        guard let request, (threeWay != nil) != on, saveEdits() else { return }
        panesAskedFor = (Self.historyKey(request.root, request.path), on)
        load(request, line: container?.canvas.editorLocation().line, preserveScroll: false)
    }

    /// Reloads when the file on disk (or the base revision) changed since it was loaded.
    ///
    /// While the file is being edited, a new date alone is not news (saving here changes it): only a change of
    /// what the file holds is. Then unsaved typing is never thrown away: the file's new text comes in as a step
    /// that ⌘Z takes back.
    func reloadIfStale(base: String?) {
        guard let request, !isLoading else { return }
        if isUnread { return load(request, line: nil, preserveScroll: false) }
        if case .commit = request.source { return }
        if case .revision = request.source { return }
        if document?.isSubmodule == true { return reloadSubmodule(request) }
        let current = Self.signature(for: request, base: base)
        guard current != signature else { return }
        guard let editor, document === editor.document else { reload(); return }
        let baseMoved = base != loadedStamp
        guard editor.root.isSSH else {
            compareWithFile(Self.readFile(editor.url), editor: editor, current: current, baseMoved: baseMoved)
            return
        }
        // Read there (#13). A write on its way is answered first, and its answer tells whether the file changed.
        guard remoteWritesOnTheirWay.isEmpty else { return }
        let sent = editor.remoteWritesSent
        Task { @MainActor [weak self] in
            let data = await HostFiles.read(editor.url)
            guard let self, self.editor === editor, self.request == request, !self.isLoading,
                  editor.remoteWritesSent == sent, self.remoteWritesOnTheirWay.isEmpty else { return }
            self.compareWithFile(data, editor: editor, current: current, baseMoved: baseMoved)
        }
    }

    /// The commit a submodule is at (#170) shows in no date or size: git is asked again. What is on screen stays, with
    /// what is selected in it, while the answer is the same.
    private func reloadSubmodule(_ request: DiffRequest) {
        Task { @MainActor [weak self] in
            let fresh = await DiffLoader.load(request)
            guard let self, self.request == request, !self.isLoading, let shown = self.document, shown.isSubmodule, !fresh.isUnread,
                  !fresh.isSubmodule || fresh.left.lines != shown.left.lines || fresh.right.lines != shown.right.lines else { return }
            self.reload()
        }
    }

    /// `data`, just read from the file being edited (nil when it is gone), against what was last read or written.
    private func compareWithFile(_ data: Data?, editor: EditorSession, current: String, baseMoved: Bool) {
        if let data, TextCodec.fingerprint(data) == editor.diskFingerprint {
            // The file holds what was read or written here.
            if baseMoved {
                // Committed, say: the same text against a new base. Typing is written first; the history comes along.
                if saveEdits() { reload() }
            } else {
                signature = current
            }
            return
        }
        guard editor.isDirty || editor.marked != nil else {
            reload()
            return
        }
        guard let data else {
            signature = current
            onToast?(L("The file was deleted · your changes are kept here, not written", "文件已被删除 · 修改还在这里，没有写入"))
            return
        }
        takeDiskVersion(data)
        signature = current
        if baseMoved { reload() }
    }

    func clear() {
        saveEdits()
        isStandalone = false
        loadTask?.cancel()
        unreadTask?.cancel()
        blameTask?.cancel()
        annotationHover = nil
        request = nil
        endEditing()
        document = nil
        documentRequest = nil
        isLoading = false
        hunkCount = 0
        focusedHunk = nil
        container?.canvas.runnablePath = nil
        container?.show(nil, mode: canvasMode, preserveScroll: false)
        container?.canvas.showsRevertButtons = false
        container?.canvas.conflicts = []
        conflictCount = 0
        refreshMarkdown()
        onDocumentChanged?()
    }

    private(set) var baseStamp: String?

    func setBaseStamp(_ stamp: String?) { baseStamp = stamp }

    /// A merge, rebase, cherry-pick or revert is going on in the project on screen.
    private(set) var isMerging = false

    func setMerging(_ merging: Bool) {
        guard isMerging != merging else { return }
        isMerging = merging
        if !isLoading { refreshConflicts() }
    }

    /// The file on screen is read again without writing what was typed first: that comes back over it (see `keepsTyping`).
    func reloadKeepingTyping() {
        guard let request else { return }
        keepsTyping = true
        load(request, line: nil, preserveScroll: true)
    }

    private func load(_ request: DiffRequest, line: Int?, preserveScroll: Bool, place: ViewerPlace? = nil) {
        let threePanes = showsThreePanes(request)
        // Leaving the text, or reading it again: what was typed goes to the file first.
        if keepsTyping, request != self.request { keepsTyping = false }
        if !keepsTyping { saveEdits() }
        if self.request != request {
            if let leaving = self.request {
                // One left before it was read goes back to where it was going.
                if isLoading, let pendingPlace {
                    onLeave?(leaving, pendingPlace)
                } else if !isLoading, document != nil, let container {
                    onLeave?(leaving, ViewerPlace(origin: container.scrollOrigin, page: markdownPlace))
                }
            }
            pendingPlace = place
        }
        let showsIt = !isLoading && self.request == request && document?.isUnread == false
        if self.request != request { unreadTries = 0 }
        unreadTask?.cancel()
        self.request = request
        pendingLine = line
        loadTask?.cancel()
        isLoading = true
        let stamp = baseStamp
        loadTask = Task { @MainActor [weak self] in
            // Taken before the file is read: a tool may write it once more meanwhile, and that is news (#172). Not on the main
            // thread: a disk that has gone to sleep takes seconds to say (#207).
            let signature = await Task.detached { Self.signature(for: request, base: stamp) }.value
            let doc = await DiffLoader.load(request, threePanes: threePanes)
            guard let self, !Task.isCancelled, self.request == request else { return }
            if doc.isUnread { self.askAgainLater() } else { self.unreadTries = 0 }
            if doc.isUnread, showsIt {
                // What is on screen stays there, and the next look at the file asks again (#172).
                self.signature = nil
                self.isLoading = false
                self.pendingLine = nil
                return
            }
            self.signature = signature
            self.loadedStamp = stamp
            self.apply(doc, preserveScroll: preserveScroll)
        }
    }

    /// Git or the disk may give the file a moment later, and until then nothing else need happen in the project (#172):
    /// asks again after a second, then after two, four, up to half a minute. What is on another computer is looked at
    /// every few seconds anyway.
    private func askAgainLater() {
        guard request?.root.isSSH == false else { return }
        let pause = min(1 << min(unreadTries, 5), 30)
        unreadTries += 1
        unreadTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(pause) * 1_000_000_000)
            guard !Task.isCancelled, let self else { return }
            self.reloadIfStale(base: self.baseStamp)
        }
    }

    private func apply(_ doc: DiffDocument, preserveScroll: Bool) {
        // Typing that went on while this was loading.
        var caret: EditorSession.Selection?
        if let previous = editor, let request {
            let sameFile = previous.root == request.root && previous.path == request.path
            if previous.isDirty, !keepsTyping {
                let saved = saveEdits()
                if saved, sameFile {
                    // What was just read is older than what is on screen: read it again.
                    load(request, line: pendingLine, preserveScroll: true)
                    return
                }
            }
            if sameFile, preserveScroll { caret = container?.canvas.editSelection }
        }
        endEditing()
        if let asked = panesAskedFor, asked.three, let request, asked.key == Self.historyKey(request.root, request.path),
           doc.threeWay == nil, !doc.isUnread {
            onToast?(L("This file cannot be shown in three panes", "这个文件没法用三栏显示"))
        }
        panesAskedFor = nil
        document = doc
        documentRequest = request
        isLoading = false
        hunkCount = differenceCount
        loadMilliseconds = doc.loadMilliseconds
        let previousFocus = focusedHunk
        focusedHunk = nil
        armed = nil
        container?.canvas.runnablePath = runnablePath
        container?.show(doc, mode: canvasMode, preserveScroll: preserveScroll)
        container?.canvas.showsRevertButtons = canRevertHunks
        beginEditing(doc, caret: caret)
        keepsTyping = false
        if !preserveScroll { pendingMarkdownPlace = nil }
        refreshMarkdown()
        refreshConflicts()
        annotationHover = nil
        if annotating { loadAnnotations() }
        if preserveScroll {
            if let previousFocus, previousFocus < doc.hunks.count {
                focusedHunk = previousFocus
                container?.canvas.focusedHunk = previousFocus
            }
        } else {
            position(doc)
        }
        if findVisible, !findQuery.isEmpty { runFind(reveal: false) }
        onDocumentChanged?()
    }

    /// Initial viewport: the requested line, else the first change (as IntelliJ does).
    private func position(_ doc: DiffDocument) {
        guard let container else { return }
        let place = pendingPlace
        pendingPlace = nil
        container.whenLaidOut { [weak self, weak container] in
            guard let self, let container, self.document === doc else { return }
            self.detachedFromFocus = false
            if let place, self.pendingLine == nil {
                // A tab coming back: where it was left.
                container.restore(origin: place.origin)
                self.restoreMarkdown(place.page)
            } else if let line = self.pendingLine {
                self.pendingLine = nil
                self.reveal(line: line)
            } else if let threeWay = doc.threeWay {
                // The first conflict still open, or the first change.
                if let stop = self.landOnLastHunk ? threeWay.stops.last : threeWay.stops.first {
                    container.canvas.placeCaret(line: stop.rows.lowerBound)
                    let row = Int(doc.virtualStart(ofRows: stop.rows, side: .right))
                    if row > container.visibleRowCount / 3 { container.scroll(toRow: row, fraction: 0.2, animated: false) }
                } else if container.canvas.editSelection == nil {
                    container.canvas.placeCaret(line: 0)
                }
            } else if !doc.hunks.isEmpty, case .text = doc.content, !doc.isPlainFile {
                let index = self.landOnLastHunk ? doc.hunks.count - 1 : 0
                self.focusedHunk = index
                container.canvas.focusedHunk = index
                // Ready to type where the change is, as the IDE's diff puts its caret there.
                container.canvas.placeCaret(line: doc.hunks[index].rightStart)
                let row = container.canvas.hunkRow(index)
                if row > container.visibleRowCount / 3 {
                    container.scroll(toRow: row, fraction: 0.2, animated: false)
                }
                if self.markdownMode == .rendered { self.showInMarkdown(.start(doc.hunks[index].rightStart)) }
            } else {
                if container.canvas.editSelection == nil { container.canvas.placeCaret(line: 0) }
                if self.markdownMode == .rendered { self.showInMarkdown(.top(line: 0, fraction: 0)) }
            }
            self.landOnLastHunk = false
        }
    }

    nonisolated static func signature(for request: DiffRequest, base: String?) -> String {
        // A link's diff is where it leads; read as a file, it shows the file there, which changes without the link.
        "\(HostFiles.stamp(of: request.root, path: request.path, followsLink: request.source == .file))|\(base ?? "")"
    }

    // MARK: Navigation

    /// Scrolls to a 1-based line of the new side and tints it. `asShown`: the line with that number on screen, rather than in
    /// the file, which in three panes (#178) has git's markers for the conflicts still open.
    func reveal(line: Int, asShown: Bool = false) {
        guard let container, let doc = document, case .text = doc.content else { return }
        // The new side, but for two texts (#135): there, the one being typed in.
        let side = container.canvas.editSide
        let count = doc.buffer(side).lines.count
        guard count > 0 else { return }
        let row = asShown ? doc.buffer(side).line(numbered: line) : doc.threeWay?.merge.row(ofFileLine: line - 1) ?? line - 1
        let index = max(0, min(row, count - 1))
        // A line folded away comes out of its fold, caret or not (a file that cannot be edited has none).
        container.canvas.unfold(line: index, side: side)
        container.canvas.placeCaret(line: index)
        revealInMarkdown(line: index)
        container.canvas.focusLine = (side, index)
        container.scroll(toRow: container.canvas.row(forLine: index, side: side), fraction: 0.35, animated: false)
        detachedFromFocus = true
    }

    func stepDifference(_ delta: Int) {
        if let threeWay, let container { return stepConflict(delta, threeWay, in: container) }
        guard let container, let doc = document, case .text = doc.content, !doc.hunks.isEmpty else {
            stepFileWithConfirmation(delta)
            return
        }
        let canvas = container.canvas
        let count = doc.hunks.count
        var target: Int
        if let current = focusedHunk, !detachedFromFocus {
            target = current + delta
        } else if focusedHunk == nil, texts != nil, !detachedFromFocus {
            // Two texts just pasted are where the pasting left them: the differences are gone through from the start.
            target = delta > 0 ? 0 : count - 1
        } else if markdownMode == .rendered, let page = markdownView?.textView {
            // After manual scrolling, continue from what is on screen rather than the old focus.
            target = page.nextLine(of: doc.hunks.map(\.rightStart), forward: delta > 0) ?? (delta > 0 ? count : -1)
        } else if delta > 0 {
            let top = container.topRow
            target = (0..<count).first { canvas.hunkRow($0) > top } ?? count
        } else {
            let limit = container.topRow + container.visibleRowCount / 4
            target = (0..<count).last { canvas.hunkRow($0) < limit } ?? -1
        }
        guard target >= 0, target < count else {
            stepFileWithConfirmation(delta)
            return
        }
        armed = nil
        focus(hunk: target)
    }

    func focus(hunk index: Int, animated: Bool = true) {
        guard let container else { return }
        focusedHunk = index
        detachedFromFocus = false
        container.canvas.focusedHunk = index
        if let doc = document, doc.hunks.indices.contains(index) {
            container.canvas.unfold(hunk: index)
            container.canvas.placeCaret(line: container.canvas.editSide == .left ? doc.hunks[index].leftStart : doc.hunks[index].rightStart)
            revealInMarkdown(line: doc.hunks[index].rightStart)
        }
        container.scroll(toRow: container.canvas.hunkRow(index), fraction: 0.25, animated: animated)
    }

    /// F7 in three panes (#178): from the caret, or from what is in view after scrolling by hand, to the next conflict
    /// still open, and once none is, to the next change.
    private func stepConflict(_ delta: Int, _ threeWay: ThreeWayText, in container: CodeScrollContainer) {
        guard let doc = document else { return }
        let canvas = container.canvas, stops = threeWay.stops
        // Where the caret is put for a stop: one after the last line has none of its own to be in.
        let last = max(0, doc.right.lines.count - 1)
        func row(_ stop: ThreeWayText.Stop) -> Int { min(stop.rows.lowerBound, last) }
        func top(_ stop: ThreeWayText.Stop) -> Int { Int(doc.virtualStart(ofRows: stop.rows, side: .right)) }
        var target: Int?
        var isHere = false
        if !detachedFromFocus, let caret = canvas.editSelection?.head.row {
            target = delta > 0 ? stops.firstIndex { row($0) > caret } : stops.lastIndex { row($0) < caret }
            isHere = stops.contains { row($0) == caret || $0.rows.contains(caret) }
        } else if delta > 0 {
            target = stops.firstIndex { top($0) > container.topRow }
        } else {
            let limit = container.topRow + container.visibleRowCount / 4
            target = stops.lastIndex { top($0) < limit }
        }
        // One left behind further up comes before the next file.
        if target == nil, !isHere, threeWay.merge.openCount > 0 { target = delta > 0 ? 0 : stops.count - 1 }
        guard let target else { return stepFileWithConfirmation(delta) }
        armed = nil
        detachedFromFocus = false
        canvas.placeCaret(line: row(stops[target]))
        container.scroll(toRow: top(stops[target]), fraction: 0.25, animated: true)
    }

    /// At the last change the first press only hints; a second press moves to the next file.
    private func stepFileWithConfirmation(_ delta: Int) {
        if texts != nil { return stepRoundTexts(delta) }
        let left = threeWay?.merge.openCount ?? 0
        // What is next to the last change: a file, or another of Codex's turns (#206).
        var isTurn = false
        if case .turn = request?.source { isTurn = true }
        if hunkCount == 0 || (armed?.delta == delta && Date().timeIntervalSince(armed!.at) < 3) {
            armed = nil
            landOnLastHunk = delta < 0
            if onStepFile?(delta) != true {
                landOnLastHunk = false
                onToast?(isTurn ? delta > 0 ? L("No more turns", "没有更多记录了") : L("Already at the first turn", "已经是第一条记录")
                         : delta > 0 ? L("No more changed files", "没有更多变更文件了") : L("Already at the first file", "已经是第一个文件"))
            }
        } else {
            armed = (delta, Date())
            onToast?(left > 0
                ? delta > 0 ? L("Last conflict · press F7 again for the next file", "已是最后一处冲突 · 再按 F7 进入下一个文件")
                            : L("First conflict · press ⇧F7 again for the previous file", "已是第一处冲突 · 再按 ⇧F7 回到上一个文件")
                : isTurn
                ? delta > 0 ? L("Last change · press F7 again for the next turn", "已是最后一处变更 · 再按 F7 进入下一条记录")
                            : L("First change · press ⇧F7 again for the previous turn", "已是第一处变更 · 再按 ⇧F7 回到上一条记录")
                : delta > 0
                ? L("Last change · press F7 again for the next file", "已是最后一处变更 · 再按 F7 进入下一个文件")
                : L("First change · press ⇧F7 again for the previous file", "已是第一处变更 · 再按 ⇧F7 回到上一个文件"))
        }
    }

    /// Pulled past an end of the file: straight to the next or previous one, the previous at its last change.
    private func stepFileByPulling(_ delta: Int) {
        armed = nil
        landOnLastHunk = delta < 0
        if onStepFile?(delta) != true { landOnLastHunk = false }
    }

    // MARK: View options

    func toggleUnified() {
        settings.unified.toggle()
        settings.save()
        guard let container else { return }
        let focused = focusedHunk
        container.setMode(canvasMode)
        if let focused, focused < hunkCount {
            container.scroll(toRow: container.canvas.hunkRow(focused), fraction: 0.25, animated: false)
        }
        if findVisible { runFind(reveal: false) }
    }

    func toggleWhitespace() {
        settings.ignoreWhitespace.toggle()
        settings.save()
        if texts != nil { return ignoreWhitespaceInTexts(settings.ignoreWhitespace) }
        guard var request else { return }
        request.ignoreWhitespace = settings.ignoreWhitespace
        load(request, line: nil, preserveScroll: true)
    }

    func toggleWrap() {
        settings.wrapLines.toggle()
        settings.save()
        guard let container else { return }
        // The line at the top of the view stays there while the rows around it change height.
        let line = container.canvas.currentLineNumber() - 1
        container.canvas.wrapsLines = settings.wrapLines
        container.updateDocumentSize()
        container.scroll(toRow: container.canvas.row(forLine: line, side: container.canvas.editSide), fraction: 0.3, animated: false)
    }

    /// Whether holding the scroll past the end of a diff moves to the next or previous file (a setting, off by default).
    func setScrollIntoNextFile(_ on: Bool) {
        guard settings.scrollIntoNextFile != on else { return }
        settings.scrollIntoNextFile = on
        settings.save()
        NotificationCenter.default.post(name: .difScrollIntoNextFileChanged, object: nil)
    }

    /// Hears the setting change from the viewer of any window, this one included: the setting is shared, the viewers are not.
    private func observeScrollIntoNextFile() {
        guard scrollIntoNextFileObserver == nil else { return }
        let token = NotificationCenter.default.addObserver(forName: .difScrollIntoNextFileChanged, object: nil, queue: nil) { [weak self] _ in
            MainActor.assumeIsolated { self?.applyScrollIntoNextFile() }
        }
        scrollIntoNextFileObserver = NotificationToken(token)
    }

    /// Hands the container the pull past an end only while the setting is on, so that off, scrolling is left alone.
    /// A pull in progress ends with the change.
    private func applyScrollIntoNextFile() {
        guard let container else { return }
        container.stopOverscroll()
        container.onOverscroll = settings.scrollIntoNextFile && texts == nil ? { [weak self] delta in self?.stepFileByPulling(delta) } : nil
    }

    /// Folds unchanged code away, or shows it all again (#22).
    func toggleFolding() {
        settings.foldUnchanged.toggle()
        settings.save()
        guard let container else { return }
        // The line at the top of the view stays there while the code around it folds or unfolds.
        let line = container.canvas.currentLineNumber() - 1
        container.canvas.foldsUnchanged = settings.foldUnchanged
        container.updateDocumentSize()
        container.scroll(toRow: container.canvas.row(forLine: line, side: container.canvas.editSide), fraction: 0.3, animated: false)
    }

    // MARK: Folding code (#114)

    /// Whether blocks of code can fold now: text is shown, and not only as rendered Markdown.
    var canFoldCode: Bool { isTextDocument && markdownMode != .rendered }

    func foldBlock() { container?.canvas.foldBlockAtCaret() }
    func unfoldBlock() { container?.canvas.unfoldBlockAtCaret() }

    /// Every block of code folds, or unfolds, at once; the line being looked at stays in view.
    func foldAllBlocks() { keepingLineInView { $0.foldAllBlocks() } }
    func unfoldAllBlocks() { keepingLineInView { $0.unfoldAllBlocks() } }

    private func keepingLineInView(_ change: (CodeCanvasView) -> Void) {
        guard let container else { return }
        let line = container.canvas.currentLineNumber() - 1
        change(container.canvas)
        container.updateDocumentSize()
        container.scroll(toRow: container.canvas.row(forLine: line, side: container.canvas.editSide), fraction: 0.3, animated: false)
    }

    /// Shows or hides the file in miniature beside the code (#126).
    func toggleMinimap() {
        settings.showMinimap.toggle()
        settings.save()
        container?.canvas.showsMinimap = settings.showMinimap
    }

    /// Settings → Scroll bars: prominent, as VS Code draws them, or the standard thin ones.
    func setProminentScrollbars(_ on: Bool) {
        settings.prominentScrollbars = on
        settings.save()
        container?.canvas.prominentScrollbar = on
    }

    /// Settings › Fonts › Code cursor (#128): the editing caret's shape in code.
    func setCodeCursor(_ cursor: CodeCursor) {
        guard cursor != settings.codeCursor else { return }
        settings.codeCursor = cursor
        settings.save()
        container?.canvas.caretStyle = cursor
    }

    /// Changes how many unchanged lines stay around each change when folding.
    func changeFoldContext(by delta: Int) {
        let range = Settings.foldContextRange
        let context = min(range.upperBound, max(range.lowerBound, settings.foldContext + delta))
        guard context != settings.foldContext else { return }
        settings.foldContext = context
        settings.save()
        container?.canvas.foldContext = context
    }

    func changeFontSize(by delta: Double) {
        let size = min(28, max(9, settings.fontSize + delta))
        guard size != settings.fontSize else { return }
        settings.fontSize = size
        settings.save()
        applyCodeFont()
    }

    /// Draws the code in the font Settings asks for now.
    func applyCodeFont() {
        container?.canvas.codeFont = CodeFont.current(settings)
        applyMarkdownLook()
    }

    /// Gives the keyboard to the text on screen: the rendered Markdown when that is all that shows.
    func focusCanvas() {
        // Asked for the keyboard, the viewer shows if it was hidden (#43).
        onWantsKeyboard?()
        guard let container else { return }
        if markdownMode == .rendered, let text = markdownView?.textView, text.window != nil {
            text.window?.makeFirstResponder(text)
        } else {
            container.window?.makeFirstResponder(container.activeCanvas)
        }
    }

    // MARK: Find in file

    func showFind() {
        guard isTextDocument else { return }
        if let selected = container?.activeCanvas.selectedText(), !selected.isEmpty, !selected.contains("\n") {
            findQuery = selected
        }
        findVisible = true
        findFocusToken += 1
        runFind(reveal: true)
    }

    func hideFind() {
        findVisible = false
        findCount = 0
        findIndex = 0
        container?.canvas.setHighlightedRanges([[:], [:]], navigation: [], current: -1)
        container?.incoming?.setHighlightedRanges([[:], [:]], navigation: [], current: -1)
        showMarkdownMatches([], current: -1, reveal: false)
        focusCanvas()
    }

    func runFind(reveal: Bool) {
        guard let container, let doc = document, case .text = doc.content, !findQuery.isEmpty else {
            findCount = 0
            findIndex = 0
            container?.canvas.setHighlightedRanges([[:], [:]], navigation: [], current: -1)
            container?.incoming?.setHighlightedRanges([[:], [:]], navigation: [], current: -1)
            showMarkdownMatches([], current: -1, reveal: false)
            return
        }
        let query = findQuery
        // Smart case: an uppercase letter in the query makes the search case-sensitive.
        let options: NSString.CompareOptions = query == query.lowercased() ? [.caseInsensitive] : []
        let queryBytes = query.utf8.count
        var bySide: [[Int: [Range<Int>]]] = [[:], [:]]
        var navigation: [(key: Double, match: SearchMatch)] = []
        func found(in line: String) -> [Range<Int>] {
            guard line.utf8.count >= queryBytes else { return [] }
            let text = line as NSString
            var ranges: [Range<Int>] = []
            var search = NSRange(location: 0, length: text.length)
            while search.length > 0 {
                let found = text.range(of: query, options: options, range: search)
                if found.location == NSNotFound { break }
                ranges.append(found.location..<(found.location + found.length))
                let next = found.location + max(1, found.length)
                search = NSRange(location: next, length: max(0, text.length - next))
            }
            return ranges
        }

        for side in [Side.left, Side.right] {
            if side == .left, doc.isPlainFile { continue }
            let lines = doc.buffer(side).lines
            // The left side repeats every unchanged line; only its changed lines are navigation stops (all of them while a
            // text to compare it with has yet to be pasted, #135).
            var hunkIndex = 0
            for (index, line) in lines.enumerated() {
                let ranges = found(in: line)
                guard !ranges.isEmpty else { continue }
                bySide[side.rawValue][index] = ranges
                var isStop = side == .right || (texts != nil && doc.right.isBlank)
                if !isStop {
                    while hunkIndex < doc.hunks.count, doc.hunks[hunkIndex].leftStart + doc.hunks[hunkIndex].leftCount <= index { hunkIndex += 1 }
                    isStop = hunkIndex < doc.hunks.count && doc.hunks[hunkIndex].leftStart <= index
                }
                if isStop {
                    let key = doc.virtualPosition(of: index, side: side) + (side == .right ? 0.5 : 0)
                    for range in ranges { navigation.append((key, SearchMatch(side: side, line: index, range: range))) }
                }
            }
        }
        navigation.sort { $0.key != $1.key ? $0.key < $1.key : $0.match.range.lowerBound < $1.match.range.lowerBound }
        let list = navigation.map(\.match)

        // Start from the first match at or below the top of the viewport.
        var current = list.isEmpty ? -1 : 0
        let top = container.topRow
        if let ahead = list.firstIndex(where: { container.canvas.row(forLine: $0.line, side: $0.side) >= top }) { current = ahead }
        container.canvas.setHighlightedRanges(bySide, navigation: list, current: current)
        if let incoming = container.incoming, let lines = doc.threeWay?.incoming.right.lines {
            // The incoming version is lit up as well; what it has beyond the result is no stop.
            var ranges: [Int: [Range<Int>]] = [:]
            for (index, line) in lines.enumerated() {
                let found = found(in: line)
                if !found.isEmpty { ranges[index] = found }
            }
            incoming.setHighlightedRanges([[:], ranges], navigation: [], current: -1)
        }
        findCount = list.count
        findIndex = current + 1
        showMarkdownMatches(list, current: current, reveal: reveal)
        if reveal, current >= 0 { revealMatch(list[current]) }
    }

    func stepFind(_ delta: Int) {
        guard let canvas = container?.canvas, !canvas.matches.isEmpty else { return }
        let count = canvas.matches.count
        let next = ((canvas.currentMatch + delta) % count + count) % count
        canvas.setCurrentMatch(next)
        findIndex = next + 1
        showMarkdownMatches(canvas.matches, current: next, reveal: true)
        revealMatch(canvas.matches[next])
    }

    private func revealMatch(_ match: SearchMatch) {
        guard let container else { return }
        container.canvas.unfold(line: match.line, side: match.side)
        let row = container.canvas.row(forLine: match.line, side: match.side)
        if !container.shows(row: row, above: 2, below: 4) {
            container.scroll(toRow: row, fraction: 0.4, animated: true)
        }
        detachedFromFocus = true
    }

    // MARK: CodeCanvasDelegate

    func canvasDidRequestExit(_ canvas: CodeCanvasView) {
        if findVisible { hideFind() } else { onExit?() }
    }

    func canvasContextMenu(_ canvas: CodeCanvasView) -> NSMenu? { contextMenuProvider?() }

    func canvas(_ canvas: CodeCanvasView, resolveConflict index: Int, choice: ConflictChoice) {
        resolveConflict(index, choice: choice)
    }

    func canvas(_ canvas: CodeCanvasView, answerConflict index: Int, side: ConflictSide, take: Bool) {
        answerConflict(index, side, take: take)
        focusCanvas()
    }

    func canvas(_ canvas: CodeCanvasView, toggleCommitHunk index: Int) {
        onToggleCommitHunk?(index)
    }

    func canvas(_ canvas: CodeCanvasView, revertHunk index: Int) {
        guard canRevertHunks else { return }
        focusedHunk = index
        canvas.focusedHunk = index
        onRevertHunk?(index)
    }

    func canvas(_ canvas: CodeCanvasView, hoverAnnotation entry: LineAnnotations.Entry?, anchor: CGPoint) {
        let hover = entry.map { AnnotationHover(entry: $0, anchor: anchor) }
        if hover != annotationHover { annotationHover = hover }
    }

    func canvas(_ canvas: CodeCanvasView, openAnnotation entry: LineAnnotations.Entry) {
        annotationHover = nil
        onOpenAnnotation?(entry)
    }

    func canvasDidRequestRun(_ canvas: CodeCanvasView) {
        guard let path = runnablePath, let request, let document, !isLoading else { return }
        onRunFile?(request.root, path, document.right.lines.first ?? "")
    }

    func canvas(_ canvas: CodeCanvasView, didMoveDividerTo fraction: CGFloat?) {
        settings.diffSplit = fraction.map(Double.init)
        settings.save()
    }

    func canvasDidMagnify(_ canvas: CodeCanvasView, by delta: CGFloat) {
        magnification += delta
        if abs(magnification) > 0.18 {
            changeFontSize(by: magnification > 0 ? 1 : -1)
            magnification = 0
        }
    }
}


extension Notification.Name {
    /// The scroll-into-next-file setting was changed in one window; the viewers of the others follow.
    static let difScrollIntoNextFileChanged = Notification.Name("DifScrollIntoNextFileChanged")
}

/// A notification observer that is removed when this goes.
private final class NotificationToken: @unchecked Sendable {
    private let token: NSObjectProtocol

    init(_ token: NSObjectProtocol) { self.token = token }

    deinit { NotificationCenter.default.removeObserver(token) }
}
