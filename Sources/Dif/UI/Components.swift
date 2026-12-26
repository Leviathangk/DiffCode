import AppKit
import SwiftUI
import UniformTypeIdentifiers

// MARK: - AppKit bridges

struct VisualEffect: NSViewRepresentable {
    var material: NSVisualEffectView.Material = .sidebar
    var blending: NSVisualEffectView.BlendingMode = .behindWindow

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {
        view.material = material
        view.blendingMode = blending
    }
}

/// Lets a custom header act like a title bar: drag to move, double-click to zoom.
struct WindowDragArea: NSViewRepresentable {
    /// Gives what lies on it the arrow: the buttons of a title row set no pointer of their own, so one a view beside
    /// them had set (the viewer's I-beam) stayed on over them. Off behind text that can be selected.
    var setsArrow = true

    final class DragView: NSView {
        var setsArrow = true {
            didSet { if setsArrow != oldValue { window?.invalidateCursorRects(for: self) } }
        }

        override func resetCursorRects() {
            if setsArrow { addCursorRect(bounds, cursor: .arrow) }
        }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            guard trackingAreas.isEmpty else { return }
            addTrackingArea(NSTrackingArea(rect: .zero, options: [.cursorUpdate, .activeInActiveApp, .inVisibleRect], owner: self))
        }

        override func cursorUpdate(with event: NSEvent) {
            if setsArrow { NSCursor.arrow.set() } else { super.cursorUpdate(with: event) }
        }

        override func mouseDown(with event: NSEvent) {
            if event.clickCount == 2 {
                window?.performZoom(nil)
            } else {
                window?.performDrag(with: event)
            }
        }
    }

    func makeNSView(context: Context) -> DragView { DragView() }
    func updateNSView(_ view: DragView, context: Context) { view.setsArrow = setsArrow }
}

/// A single-line text field that reports arrow keys, Return and Escape, so a result list
/// can be driven from the keyboard while the field keeps focus.
struct SearchField: NSViewRepresentable {
    @Binding var text: String
    var placeholder: String
    var font: NSFont = .systemFont(ofSize: 15)
    var focusToken: Int
    /// A key pressed elsewhere that the field is to type once it has the keyboard (typing in the projects' list opens
    /// their search, #132): it goes through the field editor, so an input method composes it as it would here.
    var takeKey: (() -> NSEvent?)?
    var onMove: (Int) -> Void = { _ in }
    var onSubmit: () -> Void = {}
    var onCancel: () -> Void = {}
    var onTab: ((Bool) -> Void)?

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: SearchField
        var lastToken = Int.min
        /// The field was asked to take the keyboard and has not yet, because it was not in a window then.
        var wantsFocus = false

        init(_ parent: SearchField) { self.parent = parent }

        /// Gives the field the keyboard, if it was asked to and is in a window by now.
        @MainActor func focusIfWanted(_ field: NSTextField) {
            guard wantsFocus, let window = field.window else { return }
            wantsFocus = false
            window.makeFirstResponder(field)
            if let event = parent.takeKey?(), let editor = field.currentEditor() as? NSTextView {
                // Typed after what is there already.
                editor.setSelectedRange(NSRange(location: (editor.string as NSString).length, length: 0))
                editor.keyDown(with: event)
            } else {
                field.currentEditor()?.selectAll(nil)
            }
        }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSTextField else { return }
            // Letters an input method is still composing (pinyin before a candidate is picked) are not the text yet.
            if SearchField.isComposing(field) { return }
            if parent.text != field.stringValue { parent.text = field.stringValue }
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.scrollPageUp(_:)), #selector(NSResponder.pageUp(_:)): parent.onMove(-10)
            case #selector(NSResponder.scrollPageDown(_:)), #selector(NSResponder.pageDown(_:)): parent.onMove(10)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            case #selector(NSResponder.insertTab(_:)):
                guard let onTab = parent.onTab else { return false }
                onTab(false)
            case #selector(NSResponder.insertBacktab(_:)):
                guard let onTab = parent.onTab else { return false }
                onTab(true)
            default: return false
            }
            return true
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    /// Says when it comes into a window: a field that only now appeared can be asked to take the keyboard before
    /// it is in one (clicking the search button of the projects did that, and the typing went nowhere).
    final class Field: NSTextField {
        var onWindow: (() -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if window != nil { onWindow?() }
        }
    }

    func makeNSView(context: Context) -> NSTextField {
        let field = Field()
        let coordinator = context.coordinator
        field.onWindow = { [weak field, weak coordinator] in
            guard let field, let coordinator else { return }
            DispatchQueue.main.async { coordinator.focusIfWanted(field) }
        }
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.font = font
        field.placeholderString = placeholder
        field.delegate = context.coordinator
        field.cell?.usesSingleLineMode = true
        field.cell?.wraps = false
        field.cell?.isScrollable = true
        field.lineBreakMode = .byTruncatingTail
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return field
    }

    /// Whether an input method is composing in the field: its value then holds letters that are not the text yet.
    static func isComposing(_ field: NSTextField) -> Bool {
        (field.currentEditor() as? NSTextView)?.hasMarkedText() ?? false
    }

    func updateNSView(_ field: NSTextField, context: Context) {
        context.coordinator.parent = self
        // Never while composing: setting the value then ended the composition and left its letters in the field
        // (typing 你 started a search, and its results redrew the field halfway through the next word's pinyin).
        if !Self.isComposing(field) {
            if field.stringValue != text { field.stringValue = text }
            if field.font != font { field.font = font }
        }
        if context.coordinator.lastToken != focusToken {
            context.coordinator.lastToken = focusToken
            context.coordinator.wantsFocus = true
            // Once this update is done; a field not in a window by then takes the keyboard when it gets there.
            let coordinator = context.coordinator
            DispatchQueue.main.async { coordinator.focusIfWanted(field) }
        }
    }
}

/// Holds the AppKit view that owns keyboard focus for a custom list.
@MainActor
final class ListFocus {
    weak var view: NSView?
    func take() {
        guard let view, let window = view.window else { return }
        if window.firstResponder !== view { window.makeFirstResponder(view) }
    }
}

/// An invisible first responder that turns key presses into a closure call.
/// AppKit focus is used instead of SwiftUI's so the lists and the canvas share one focus model.
struct KeyCatcher: NSViewRepresentable {
    var focus: ListFocus
    var focusToken: Int
    /// Tells the lists apart when asking which of them has the keyboard.
    var name = KeyboardListName.list
    var onKey: (NSEvent) -> Bool
    var onFocusChange: (Bool) -> Void
    /// ⌘A, for lists that can select several rows. Nil leaves Select All disabled.
    var onSelectAll: (() -> Void)?
    /// ⌘C, for lists whose rows stand for files. Nil leaves Copy disabled.
    var onCopy: (() -> Void)?

    /// The newest focus request. A list that is only now being created (its tab was just shown)
    /// has no earlier token to compare with, so it checks here whether the request was meant for it.
    static var pending: (token: Int, time: CFTimeInterval) = (Int.min, 0)

    final class CatcherView: NSView {
        var onKey: ((NSEvent) -> Bool)?
        var onFocusChange: ((Bool) -> Void)?
        var onSelectAll: (() -> Void)? { didSet { handlesSelectAll = onSelectAll != nil } }
        /// For `responds(to:)`, which is not tied to the main thread.
        nonisolated(unsafe) private var handlesSelectAll = false
        var onCopy: (() -> Void)? { didSet { handlesCopy = onCopy != nil } }
        nonisolated(unsafe) private var handlesCopy = false
        var lastToken = Int.min

        override var acceptsFirstResponder: Bool { true }
        override func selectAll(_ sender: Any?) { onSelectAll?() }
        /// The Edit menu's Copy keeps ⌘C to itself even while it is disabled: the key never reaches `keyDown`.
        @objc func copy(_ sender: Any?) { onCopy?() }
        override func responds(to selector: Selector!) -> Bool {
            if selector == #selector(selectAll(_:)) { return handlesSelectAll }
            if selector == #selector(copy(_:)) { return handlesCopy }
            return super.responds(to: selector)
        }
        override func keyDown(with event: NSEvent) {
            if onKey?(event) != true { super.keyDown(with: event) }
        }
        override func becomeFirstResponder() -> Bool { onFocusChange?(true); return true }
        override func resignFirstResponder() -> Bool { onFocusChange?(false); return true }
    }

    func makeNSView(context: Context) -> CatcherView {
        let view = CatcherView()
        view.identifier = NSUserInterfaceItemIdentifier(name)
        focus.view = view
        return view
    }

    func updateNSView(_ view: CatcherView, context: Context) {
        focus.view = view
        view.onKey = onKey
        view.onFocusChange = onFocusChange
        view.onSelectAll = onSelectAll
        view.onCopy = onCopy
        if view.lastToken != focusToken {
            let first = view.lastToken == Int.min
            view.lastToken = focusToken
            let requested = Self.pending.token == focusToken && CACurrentMediaTime() - Self.pending.time < 1
            if !first || requested {
                DispatchQueue.main.async { view.window?.makeFirstResponder(view) }
            }
        }
    }
}

// MARK: - Keyboard-driven list

enum KeyboardListName {
    static let list = "list"
    static let tree = "tree"
    /// The projects' list (#132).
    static let projects = "projects"
    /// The Git graph's: its commits, its branches, and the files of the commit picked.
    static let graph = "graph"
    static let branches = "branches"
    static let graphFiles = "graphfiles"

    /// Whether a list of that name is in the sidebar: the file tree or the projects.
    static func isSidebar(_ name: String?) -> Bool { name == tree || name == projects }

    static func isGraph(_ name: String?) -> Bool { name == graph || name == branches || name == graphFiles }
}

/// A list's own rows dropped onto one of its rows (#81: the file tree moves a file into the folder it lands on).
struct ListDrop<Row> {
    /// Whether rows dragged from this list (as the files they stand for) can land on `row`: the id of the row to
    /// outline while they hover there ("" for none), or nil when they cannot.
    var outline: (_ row: Row, _ dragged: [URL]) -> String?
    var perform: (_ row: Row, _ dragged: [URL]) -> Void
}

/// What a list is dragging right now, so that a drop can tell its own rows from files dragged in from elsewhere.
@MainActor
enum RowDrag {
    static var current: (list: String, urls: [URL])?
    #if DEBUG
    /// For tests: told of a drag in place of one that begins, which would go on with the real mouse.
    static var instead: (([URL]) -> Void)?
    #endif
}

/// What a press on a row is. A hand in a hurry slips a little as it clicks: SwiftUI takes some 4 points of that for a click and no
/// more, and a drag of the row's files begun instead has macOS wait for the Dock, twice for up to 2 seconds.
enum RowPress: Equatable {
    case click
    /// A click that slips, or may still become a drag: the row does not see the pointer move.
    case slip
    case drag

    /// How far a click may slip: less than the height of a row.
    static let farthestSlip: CGFloat = 20

    /// The button is down for `time`, and the pointer `way` from where it was pressed. Near there it takes a while to be a drag, as a
    /// click that slips is over by then; farther off the hand is on its way somewhere, unless it lets go at once.
    static func held(_ way: CGFloat, for time: TimeInterval) -> RowPress {
        way < 3 ? .click : way < 5 || time < (way <= farthestSlip ? 0.3 : 0.15) ? .slip : .drag
    }

    /// The button is let go of, and no drag has begun: a click that slipped is one on the row pressed.
    static func isSlip(_ way: CGFloat) -> Bool { way >= 3 && way <= farthestSlip }
}

/// Which rows a click or an arrow key leaves selected in a list that allows several.
enum ListSelection {
    /// The rows from `anchor` to `target`, whichever comes first. Just `target` when the anchor is gone.
    static func range(in ids: [String], from anchor: String?, to target: String) -> Set<String> {
        guard let end = ids.firstIndex(of: target) else { return [] }
        guard let anchor, let start = ids.firstIndex(of: anchor) else { return [target] }
        return Set(ids[min(start, end)...max(start, end)])
    }

    /// ⌘-click: adds the row, or takes it out again. Returns the selection and the row that becomes the main one.
    static func toggle(_ id: String, in selected: Set<String>, ids: [String]) -> (selected: Set<String>, primary: String?) {
        var selected = selected
        if selected.contains(id) {
            selected.remove(id)
            return (selected, ids.last { selected.contains($0) })
        }
        selected.insert(id)
        return (selected, id)
    }
}

/// Where a list is scrolled to. A lazy stack goes through every row above the ones on screen each time it scrolls:
/// a tenth of a second at the end of 30,000 rows (#121). A longer list than `most` therefore lays out only the rows
/// around the ones on screen; all are of one height, so where the others are is known.
@MainActor
final class ListPlace {
    nonisolated static let most = 1000
    private nonisolated static let step = 40

    weak var clip: NSClipView?
    /// The first row on screen, in whole steps.
    var top = 0

    nonisolated static func top(at offset: CGFloat, rowHeight: CGFloat) -> Int {
        rowHeight > 0 ? Int(max(0, offset) / rowHeight) / step * step : 0
    }

    /// Two steps above, and below them more than the tallest screen has rows.
    nonisolated static func laidOut(of count: Int, top: Int) -> Range<Int> {
        guard count > most else { return 0..<count }
        let first = min(max(0, top - 2 * step), count - 1)
        return first..<min(count, first + 8 * step)
    }

    /// Where the list is scrolled to for a row to show, of one that shows `visible`; nil when it does already.
    nonisolated static func offset(forRow index: Int, rowHeight: CGFloat, visible: ClosedRange<CGFloat>, centered: Bool) -> CGFloat? {
        let row = padding + CGFloat(index) * rowHeight, height = visible.upperBound - visible.lowerBound
        if centered { return max(0, row + rowHeight / 2 - height / 2) }
        if row < visible.lowerBound { return max(0, row - padding) }
        if row + rowHeight > visible.upperBound { return row + rowHeight + padding - height }
        return nil
    }

    /// Over the first row and under the last one.
    nonisolated static let padding: CGFloat = 4

    func scroll(toRow index: Int, rowHeight: CGFloat, centered: Bool) {
        guard let clip else { return }
        let visible = clip.bounds.minY...clip.bounds.maxY
        guard let y = Self.offset(forRow: index, rowHeight: rowHeight, visible: visible, centered: centered) else { return }
        scroll(to: y)
    }

    private func scroll(to y: CGFloat) {
        guard let clip, let scroll = clip.enclosingScrollView, let document = clip.documentView else { return }
        clip.scroll(to: NSPoint(x: clip.bounds.origin.x, y: min(y, max(0, document.frame.height - clip.bounds.height))))
        scroll.reflectScrolledClipView(clip)
    }

    // MARK: Rows that hold their place

    /// What such a list showed last.
    struct Shown: Equatable {
        /// Whose rows they were.
        var owner: AnyHashable
        var offset: CGFloat
        /// The place of the first row on screen, and that row and all under it, down to the last one on screen.
        var first: Int
        var onScreen: [String]
        /// The main row, on screen or not.
        var main: String?
    }

    private(set) var shown: Shown?

    /// The list scrolled: keeps what is on screen now. Not while its rows are changing: `hold` needs what was there.
    func note<Row: Identifiable>(_ rows: [Row], of owner: AnyHashable, main: String?, rowHeight: CGFloat) where Row.ID == String {
        guard let clip, rowHeight > 0, shown.map({ $0.owner != owner || $0.isStill(in: rows) }) ?? true else { return }
        let offset = clip.bounds.minY
        let first = min(rows.count, Int(max(0, offset - Self.padding) / rowHeight))
        let end = min(rows.count, max(first, Int(((offset + clip.bounds.height - Self.padding) / rowHeight).rounded(.up))))
        shown = Shown(owner: owner, offset: offset, first: first, onScreen: rows[first..<end].map(\.id), main: main)
    }

    /// The list was laid out, maybe with other rows than before. Those on screen stay where they are when others came or
    /// went above them, and the main row stays in sight. SwiftUI sees to it only when the number of rows is another.
    func hold<Row: Identifiable>(_ rows: [Row], of owner: AnyHashable, main: String?, rowHeight: CGFloat) where Row.ID == String {
        if let clip, let was = shown, was.owner == owner, !was.isStill(in: rows) {
            shown = nil
            let y = was.offset(for: rows, main: main, rowHeight: rowHeight, height: clip.bounds.height)
            if abs(y - clip.bounds.minY) > 0.5 { scroll(to: y) }
        }
        note(rows, of: owner, main: main, rowHeight: rowHeight)
    }
}

extension ListPlace.Shown {
    /// The rows that were on screen are the ones at their places still.
    func isStill<Row: Identifiable>(in rows: [Row]) -> Bool where Row.ID == String {
        first + onScreen.count <= rows.count && zip(onScreen, rows[first...]).allSatisfy { $0 == $1.id }
    }

    /// How far a list that shows `height` is to be scrolled now that its rows are `rows`. At its very top it shows what comes.
    func offset<Row: Identifiable>(for rows: [Row], main now: String?, rowHeight: CGFloat, height: CGFloat) -> CGFloat where Row.ID == String {
        var y = max(0, offset)
        if y > 0 {
            let places = Dictionary(onScreen.enumerated().map { ($1, $0) }, uniquingKeysWith: min)
            // The topmost of them that is still there.
            let kept = rows.indices.lazy.compactMap { index in places[rows[index].id].map { (was: $0, now: index) } }.min { $0.was < $1.was }
            if let kept { y += CGFloat(kept.now - first - kept.was) * rowHeight }
        }
        y = min(max(0, y), max(0, CGFloat(rows.count) * rowHeight + 2 * ListPlace.padding - height))
        if let now, now != main || onScreen.contains(now), let index = rows.firstIndex(where: { $0.id == now }) {
            y = ListPlace.offset(forRow: index, rowHeight: rowHeight, visible: y...(y + height), centered: false) ?? y
        }
        return y
    }
}

/// A lazily rendered, selectable list with arrow-key navigation.
struct KeyboardList<Row: Identifiable, Content: View>: View where Row.ID == String {
    let rows: [Row]
    @Binding var selection: String?
    /// Every selected row, for lists that act on several at once (⌘-click, ⇧-click, ⇧↑↓, ⌘A).
    /// `selection` stays the main row: the one shown elsewhere and moved by the arrow keys.
    var multiSelection: Binding<Set<String>>?
    var focusToken: Int
    var name = KeyboardListName.list
    var rowHeight: CGFloat = 24
    /// Whose rows they are, for a list whose rows on screen stay in place when others come or go above them, as when a
    /// file is staged (D#156).
    var holdsPlace: AnyHashable?
    /// Extra keys (←/→/↩/Esc …). Return true when handled.
    var onKey: (NSEvent, Row?) -> Bool = { _, _ in false }
    /// A single click, after the row has been selected.
    var onClick: (Row) -> Void = { _ in }
    var onDoubleClick: (Row) -> Void = { _ in }
    var onLastRowAppear: (() -> Void)?
    /// Bump to centre the selected row, however far away it is.
    var revealToken = 0
    /// Reports how far the list is scrolled, in points.
    var onScroll: ((CGFloat) -> Void)?
    /// Rows that can be clicked but never selected (section headers); the arrow keys step over them.
    var canSelect: ((Row) -> Bool)?
    /// A row's right-click menu, built on the click. One AppKit view over the whole list hands it out: a SwiftUI
    /// `.contextMenu` keeps some 20 KB alive for every row ever shown, which adds up in a long list.
    var menu: ((Row) -> NSMenu?)?
    /// ⌘C, for lists whose rows stand for files.
    var onCopy: (() -> Void)?
    /// Files a row stands for, to drag out of the window (into Finder, a mail, a chat, another app's terminal).
    /// The same AppKit view starts the drag, so the rows carry no drag gesture of their own.
    var dragURLs: ((Row) -> [URL])?
    /// Rows of this list dropped back onto it; needs `dragURLs`.
    var drop: ListDrop<Row>?
    @ViewBuilder var content: (Row, _ selected: Bool, _ focused: Bool) -> Content

    @State private var isFocused = false
    @State private var focus = ListFocus()
    /// Where a ⇧-extended selection started.
    @State private var anchor: String?
    /// The row outlined under rows being dragged onto the list.
    @State private var dropOutline: String?
    @State private var place = ListPlace()
    /// Written as a long list scrolls on, to lay out the rows there; `place` knows where that is.
    @State private var layoutTop = 0

    /// The rows laid out: all of them, or in a long list those around the ones on screen.
    private var laidOut: Range<Int> {
        _ = layoutTop
        return ListPlace.laidOut(of: rows.count, top: place.top)
    }

    var body: some View {
        let range = laidOut
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(rows[range]) { row in
                        let selected = row.id == selection || (multiSelection?.wrappedValue.contains(row.id) ?? false)
                        content(row, selected, isFocused)
                            .frame(height: UI.s(rowHeight))
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(selected ? (isFocused ? Color.difSelection : Color.difHover) : Color.clear)
                                    .padding(.horizontal, 6)
                            )
                            .overlay {
                                if dropOutline == row.id {
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .strokeBorder(Color.difAccent, lineWidth: 1.5)
                                        .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.difAccent.opacity(0.1)))
                                        .padding(.horizontal, 6)
                                        .allowsHitTesting(false)
                                }
                            }
                            .contentShape(Rectangle())
                            .onTapGesture {
                                let flags = NSApp.currentEvent?.modifierFlags ?? []
                                focus.take()
                                if let canSelect, !canSelect(row) {
                                    onClick(row)
                                    return
                                }
                                if let multi = multiSelection, flags.contains(.command) {
                                    var current = multi.wrappedValue
                                    if let selection { current.insert(selection) }
                                    let result = ListSelection.toggle(row.id, in: current, ids: rows.map(\.id))
                                    multi.wrappedValue = result.selected
                                    anchor = row.id
                                    selection = result.primary
                                    return
                                }
                                if let multi = multiSelection, flags.contains(.shift) {
                                    multi.wrappedValue = ListSelection.range(in: rows.map(\.id), from: anchor ?? selection, to: row.id)
                                    selection = row.id
                                    return
                                }
                                pick(row.id)
                                if (NSApp.currentEvent?.clickCount ?? 1) >= 2 { onDoubleClick(row) } else { onClick(row) }
                            }
                            .id(row.id)
                            .onAppear {
                                if row.id == rows.last?.id { onLastRowAppear?() }
                            }
                    }
                }
                // The room of the rows left out, so that everything stays where it is.
                .padding(.top, CGFloat(range.lowerBound) * UI.s(rowHeight))
                .padding(.bottom, CGFloat(rows.count - range.upperBound) * UI.s(rowHeight))
                .onDrop(of: [UTType.fileURL], delegate: RowDropDelegate(list: name, rowHeight: UI.s(rowHeight), outline: $dropOutline,
                                                                           row: { index in rows.indices.contains(index) ? rows[index] : nil },
                                                                           drop: drop))
                .overlay {
                    RowMenuCatcher(list: name, rowHeight: UI.s(rowHeight),
                                   menu: menu.map { menu in { index in rows.indices.contains(index) ? menu(rows[index]) : nil } },
                                   drag: dragURLs.map { urls in { index in rows.indices.contains(index) ? urls(rows[index]) : [] } })
                }
                .padding(.vertical, ListPlace.padding)
                .background(alignment: .topLeading) {
                    ScrollProbe(onLayout: holdsPlace.map { owner in
                        { place.hold(rows, of: owner, main: selection, rowHeight: UI.s(rowHeight)) }
                    }) { clip in
                        let offset = max(0, clip.bounds.origin.y)
                        place.clip = clip
                        place.top = ListPlace.top(at: offset, rowHeight: UI.s(rowHeight))
                        if rows.count > ListPlace.most, layoutTop != place.top { layoutTop = place.top }
                        if let holdsPlace { place.note(rows, of: holdsPlace, main: selection, rowHeight: UI.s(rowHeight)) }
                        onScroll?(offset)
                    }
                    .frame(width: 1, height: 1)
                }
            }
            .background(KeyCatcher(focus: focus, focusToken: focusToken, name: name, onKey: { handle($0, proxy) },
                                   onFocusChange: { isFocused = $0 },
                                   onSelectAll: multiSelection.map { multi in { multi.wrappedValue = Set(rows.map(\.id)) } },
                                   onCopy: onCopy))
            .onChange(of: selection) { _, id in
                if let id { reveal(id, proxy) }
                // The main row was moved from outside (another file opened, a refresh): the rest of the selection goes.
                if let multi = multiSelection, !(id.map(multi.wrappedValue.contains) ?? multi.wrappedValue.isEmpty) {
                    multi.wrappedValue = id.map { [$0] } ?? []
                    anchor = id
                }
            }
            .onChange(of: revealToken) { _, _ in
                // After this update's layout, so rows that were just revealed can be scrolled to.
                DispatchQueue.main.async {
                    if let id = selection { reveal(id, proxy, centered: true) }
                }
            }
        }
    }

    /// Scrolls to a row: as little as it takes, or until it is in the middle.
    private func reveal(_ id: String, _ proxy: ScrollViewProxy, centered: Bool = false) {
        // SwiftUI goes through a list row by row to find one, and does not know those left out of a long one.
        if rows.count > ListPlace.most, let index = rows.firstIndex(where: { $0.id == id }) {
            place.scroll(toRow: index, rowHeight: UI.s(rowHeight), centered: centered)
        } else if centered {
            withAnimation(.snappy(duration: 0.22)) { proxy.scrollTo(id, anchor: .center) }
        } else {
            proxy.scrollTo(id)
        }
    }

    /// A plain click or arrow key: this row and nothing else.
    private func pick(_ id: String) {
        multiSelection?.wrappedValue = [id]
        anchor = id
        selection = id
    }

    private func handle(_ event: NSEvent, _ proxy: ScrollViewProxy) -> Bool {
        let index = rows.firstIndex { $0.id == selection }
        func select(_ target: Int) {
            guard !rows.isEmpty else { return }
            var position = min(rows.count - 1, max(0, target))
            if let canSelect {
                // Step past rows that cannot be selected, in the direction of travel; stay put at either end.
                var step = position >= (index ?? -1) ? 1 : -1
                // Home and End look for the first and last selectable row.
                if target <= 0 { step = 1 } else if target >= rows.count - 1 { step = -1 }
                while rows.indices.contains(position), !canSelect(rows[position]) { position += step }
                guard rows.indices.contains(position) else { return }
            }
            let id = rows[position].id
            if let multi = multiSelection, event.modifierFlags.contains(.shift) {
                multi.wrappedValue = ListSelection.range(in: rows.map(\.id), from: anchor ?? selection, to: id)
                selection = id
            } else {
                pick(id)
            }
        }
        switch event.keyCode {
        case 125: select((index ?? -1) + 1)
        case 126: select((index ?? rows.count) - 1)
        case 121: select((index ?? -1) + 12)
        case 116: select((index ?? rows.count) - 12)
        case 115: select(0)
        case 119: select(rows.count - 1)
        default: return onKey(event, index.map { rows[$0] })
        }
        return true
    }
}

/// Rows of a list dragged back onto it (#81). Only what the list itself is dragging lands; files from elsewhere pass
/// on to the window, which opens folders dropped on it.
private struct RowDropDelegate<Row>: DropDelegate {
    var list: String
    var rowHeight: CGFloat
    @Binding var outline: String?
    var row: (Int) -> Row?
    var drop: ListDrop<Row>?

    private func target(_ info: DropInfo) -> (row: Row, urls: [URL], outline: String)? {
        guard let drop, rowHeight > 0, let dragged = RowDrag.current, dragged.list == list,
              info.location.y >= 0, let row = row(Int(info.location.y / rowHeight)),
              let outline = drop.outline(row, dragged.urls) else { return nil }
        return (row, dragged.urls, outline)
    }

    func validateDrop(info: DropInfo) -> Bool {
        drop != nil && RowDrag.current?.list == list
    }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        let found = target(info)
        let id = found.map { $0.outline.isEmpty ? nil : $0.outline } ?? nil
        if outline != id { outline = id }
        return DropProposal(operation: found == nil ? .forbidden : .move)
    }

    func dropExited(info: DropInfo) {
        outline = nil
    }

    func performDrop(info: DropInfo) -> Bool {
        outline = nil
        guard let found = target(info) else { return false }
        drop?.perform(found.row, found.urls)
        return true
    }
}

/// Lies over a list of rows of one height and gives them their right-click menu, and drags their files out of the
/// window. Only a right-click (or ⌃-click) stops here; every other click, and the scroll wheel, goes through to the
/// rows. A drag, and a click that slips, is noticed on its way to them (a local event monitor, there only while the list
/// is on screen).
private struct RowMenuCatcher: NSViewRepresentable {
    var list: String
    var rowHeight: CGFloat
    var menu: ((Int) -> NSMenu?)?
    var drag: ((Int) -> [URL])?

    func makeNSView(context: Context) -> CatcherView { CatcherView() }

    func updateNSView(_ view: CatcherView, context: Context) {
        view.list = list
        view.rowHeight = rowHeight
        view.menuForRow = menu
        view.urlsForRow = drag
    }

    final class CatcherView: NSView, NSDraggingSource {
        var list = ""
        var rowHeight: CGFloat = 24
        var menuForRow: ((Int) -> NSMenu?)?
        var urlsForRow: ((Int) -> [URL])?
        /// Removed when the view leaves its window; `deinit` only covers a view freed while still in one.
        nonisolated(unsafe) private var monitor: Any?
        /// Where a press on a row started, in window coordinates, on which row and when, and whether the row turned out to have
        /// nothing to drag.
        private var press: (point: NSPoint, row: Int, time: TimeInterval, stays: Bool)?

        override var isFlipped: Bool { true }

        override func hitTest(_ point: NSPoint) -> NSView? {
            // The rows of a list without a menu here may have one of their own.
            guard menuForRow != nil, let event = NSApp.currentEvent else { return nil }
            let wantsMenu = event.type == .rightMouseDown || (event.type == .leftMouseDown && event.modifierFlags.contains(.control))
            return wantsMenu ? super.hitTest(point) : nil
        }

        override func menu(for event: NSEvent) -> NSMenu? {
            let point = convert(event.locationInWindow, from: nil)
            guard rowHeight > 0, point.y >= 0 else { return nil }
            return menuForRow?(Int(point.y / rowHeight))
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            updateMonitor()
        }

        private func updateMonitor() {
            if window != nil, monitor == nil {
                monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .leftMouseDragged, .leftMouseUp]) { [weak self] event in
                    guard let self else { return event }
                    return self.handle(event)
                }
            } else if window == nil, let monitor {
                NSEvent.removeMonitor(monitor)
                self.monitor = nil
                press = nil
            }
        }

        /// The event as the row is to see it, if at all.
        private func handle(_ event: NSEvent) -> NSEvent? {
            guard event.window === window, rowHeight > 0 else { return event }
            let way = press.map { hypot(event.locationInWindow.x - $0.point.x, event.locationInWindow.y - $0.point.y) } ?? 0
            switch event.type {
            case .leftMouseDown:
                press = nil
                let point = convert(event.locationInWindow, from: nil)
                // Only a press on this list's rows, not on something lying over it (a dropdown, a dialog).
                // `hitTest` takes a point in the coordinates of the view's superview.
                guard visibleRect.contains(point), !event.modifierFlags.contains(.control),
                      let scroll = enclosingScrollView, let content = window?.contentView, let frame = content.superview,
                      let hit = content.hitTest(frame.convert(event.locationInWindow, from: nil)), hit.isDescendant(of: scroll) else { return event }
                press = (event.locationInWindow, Int(point.y / rowHeight), event.timestamp, urlsForRow == nil)
                return event
            case .leftMouseDragged:
                guard let start = press else { return event }
                switch RowPress.held(way, for: event.timestamp - start.time) {
                case .click: return event
                case .slip: return nil
                case .drag: break
                }
                let urls = start.stays ? [] : urlsForRow?(start.row) ?? []
                if urls.isEmpty, way <= RowPress.farthestSlip {
                    press?.stays = true
                    return nil
                }
                press = nil
                note(urls.isEmpty ? "left the row" : "a drag", way, event, start.time)
                if !urls.isEmpty { beginDrag(urls, event: event, from: convert(event.locationInWindow, from: nil)) }
                // The row hears of this one: it is no click any more.
                return event
            default:
                guard let start = press else { return event }
                press = nil
                note(RowPress.isSlip(way) ? "a slip" : way < 3 ? "a click" : "a flick", way, event, start.time)
                guard RowPress.isSlip(way) else { return event }
                // Let go of where it was pressed, as far as the row can tell.
                return NSEvent.mouseEvent(with: event.type, location: start.point, modifierFlags: event.modifierFlags, timestamp: event.timestamp,
                                          windowNumber: event.windowNumber, context: nil, eventNumber: event.eventNumber,
                                          clickCount: event.clickCount, pressure: event.pressure) ?? event
            }
        }

        /// For the trials with a real mouse: what a press was taken for.
        private func note(_ what: String, _ way: CGFloat, _ event: NSEvent, _ began: TimeInterval) {
            #if DEBUG || DIF_HOOKS
            FileHandle.standardError.write(Data(String(format: "press: %@, %.0f ms, %.1f points\n", what, (event.timestamp - began) * 1000, way).utf8))
            #endif
        }

        private func beginDrag(_ urls: [URL], event: NSEvent, from point: NSPoint) {
            #if DEBUG
            if let instead = RowDrag.instead { return instead(urls) }
            #endif
            let items = urls.enumerated().map { index, url -> NSDraggingItem in
                let item = NSDraggingItem(pasteboardWriter: url as NSURL)
                let icon = FileIcon.picture(of: url)
                // Fanned out a little, so several files look like several.
                let offset = CGFloat(min(index, 4)) * 4
                item.setDraggingFrame(NSRect(x: point.x - icon.size.width / 2 + offset, y: point.y - icon.size.height / 2 + offset,
                                             width: icon.size.width, height: icon.size.height), contents: icon)
                return item
            }
            RowDrag.current = (list, urls)
            let session = beginDraggingSession(with: items, event: event, source: self)
            session.animatesToStartingPositionsOnCancelOrFail = true
            session.draggingFormation = .pile
            #if DEBUG || DIF_HOOKS
            FileHandle.standardError.write(Data("drag: began \(urls.map(\.lastPathComponent))\n".utf8))
            #endif
        }

        /// A copy outside the app (Finder never moves a file out of the repository). Inside it, a move within the list
        /// (the file tree's, #81), or a copy of the path (into a terminal); the window takes no folders from a list.
        nonisolated func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
            context == .outsideApplication ? [.copy, .generic] : [.move, .copy]
        }

        nonisolated func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint, operation: NSDragOperation) {
            Task { @MainActor in RowDrag.current = nil }
        }

        deinit {
            if let monitor { NSEvent.removeMonitor(monitor) }
        }
    }
}

/// Hands out the clip view of the scroll view around it whenever that scrolls. Sits inside the scrolled content and
/// listens to the clip view: SwiftUI's own geometry preferences do not change while a list scrolls on macOS.
private struct ScrollProbe: NSViewRepresentable {
    /// The content was laid out after it may have changed, and is not on screen yet.
    var onLayout: (() -> Void)?
    var onScroll: (NSClipView) -> Void

    func makeNSView(context: Context) -> ProbeView { ProbeView() }
    func updateNSView(_ view: ProbeView, context: Context) {
        view.onScroll = onScroll
        view.onLayout = onLayout
        if onLayout != nil { view.needsLayout = true }
    }

    final class ProbeView: NSView {
        var onScroll: ((NSClipView) -> Void)?
        var onLayout: (() -> Void)?
        private weak var observed: NSClipView?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            attach()
        }

        override func viewDidMoveToSuperview() {
            super.viewDidMoveToSuperview()
            attach()
        }

        private func attach() {
            let clip = window == nil ? nil : enclosingScrollView?.contentView
            guard clip !== observed else { return }
            if let observed {
                NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: observed)
            }
            observed = clip
            guard let clip else { return }
            clip.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(self, selector: #selector(boundsChanged),
                                                   name: NSView.boundsDidChangeNotification, object: clip)
            boundsChanged()
        }

        @objc private func boundsChanged() {
            guard let observed else { return }
            onScroll?(observed)
        }

        override func layout() {
            super.layout()
            onLayout?()
        }

        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}

// MARK: - Small controls

struct IconButton: View {
    var symbol: String
    var help: String
    var isActive = false
    var size: CGFloat = 13
    /// Off: dimmed and deaf, for a button that would do nothing now.
    var isEnabled = true
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.ui(size: size, weight: .medium))
                .foregroundStyle(!isEnabled ? Color.difText3.opacity(0.6) : (isActive ? Color.difAccent : Color.difText2))
                .frame(width: UI.s(26), height: UI.s(24))
                .background(
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(isActive ? Color.difSelection : (hovering && isEnabled ? Color.difHover : Color.clear))
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .onHover { hovering = $0 }
        .help(help)
    }
}

/// A button that says in words what it does, in a row of icons.
struct LabelButton: View {
    var symbol: String
    var title: String
    var help: String
    var action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Image(systemName: symbol).font(.ui(size: 10, weight: .semibold))
                Text(title).font(.ui(size: 11.5, weight: .medium))
            }
            .foregroundStyle(hovering ? Color.difText : Color.difText2)
            .padding(.horizontal, 7)
            .frame(height: UI.s(22))
            .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(hovering ? Color.difHover : Color.clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(help)
    }
}

/// A keyboard shortcut rendered as key caps.
struct KeyCaps: View {
    var shortcut: String
    var size: CGFloat = 11

    var body: some View {
        if !shortcut.isEmpty {
            Text(shortcut)
                .font(.ui(size: size, weight: .medium, design: .rounded))
                .foregroundStyle(Color.difText2)
                .padding(.horizontal, 5)
                .padding(.vertical, 1.5)
                .background(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(Color.difChip))
        }
    }
}

/// Esc at the end of a panel's title row: a click on it closes the panel, as the key does (D#175).
struct EscButton: View {
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            KeyCaps(shortcut: "Esc")
                .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).fill(hovering ? Color.difHover : Color.clear))
                .padding(5)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(L("Close", "关闭"))
        .accessibilityLabel(L("Close", "关闭"))
        .padding(-5)
    }
}

struct StatBadge: View {
    var additions: Int?
    var deletions: Int?
    var size: CGFloat = 11

    var body: some View {
        HStack(spacing: 5) {
            if let additions, additions > 0 {
                Text("+\(additions)").foregroundStyle(Color.difAdded)
            }
            if let deletions, deletions > 0 {
                Text("−\(deletions)").foregroundStyle(Color.difRemoved)
            }
        }
        .font(.ui(size: size, weight: .medium, design: .monospaced))
        .lineLimit(1)
        .fixedSize()
    }
}

/// A file-type glyph, tinted by language family.
struct FileIcon: View {
    var path: String
    var size: CGFloat = 12

    private static let table: [String: (String, UInt32)] = [
        "kt": ("k.square.fill", 0x8B6CF6), "kts": ("k.square.fill", 0x8B6CF6),
        "java": ("j.square.fill", 0xE8833A), "swift": ("swift", 0xF05138),
        "xml": ("chevron.left.forwardslash.chevron.right", 0xE0914A),
        "html": ("chevron.left.forwardslash.chevron.right", 0xE0714A),
        "json": ("curlybraces", 0xD9A520), "yaml": ("list.bullet.indent", 0xC9566B), "yml": ("list.bullet.indent", 0xC9566B),
        "gradle": ("gearshape.fill", 0x3BA99C), "properties": ("gearshape.fill", 0x8C93A1), "toml": ("gearshape.fill", 0x8C93A1),
        "md": ("text.alignleft", 0x4C9FE8), "txt": ("text.alignleft", 0x8C93A1),
        "js": ("j.square.fill", 0xE2C12E), "ts": ("t.square.fill", 0x3D8FD9), "tsx": ("t.square.fill", 0x3D8FD9), "jsx": ("j.square.fill", 0xE2C12E),
        "py": ("p.square.fill", 0x4B8BBE), "go": ("g.square.fill", 0x2AB3CF), "rs": ("r.square.fill", 0xD9773A),
        "c": ("c.square.fill", 0x5A8FD6), "h": ("h.square.fill", 0x8D6FD1), "cpp": ("c.square.fill", 0x5A8FD6), "cc": ("c.square.fill", 0x5A8FD6),
        "m": ("m.square.fill", 0x5A8FD6), "mm": ("m.square.fill", 0x5A8FD6), "dart": ("d.square.fill", 0x2CB7F6),
        "sh": ("terminal.fill", 0x6FBF73), "css": ("number", 0x4C9FE8), "scss": ("number", 0xCF649A), "sql": ("cylinder.split.1x2.fill", 0xD9A520),
        "png": ("photo.fill", 0xB46BD6), "jpg": ("photo.fill", 0xB46BD6), "jpeg": ("photo.fill", 0xB46BD6), "webp": ("photo.fill", 0xB46BD6),
        "gif": ("photo.fill", 0xB46BD6), "svg": ("photo.fill", 0xE0914A), "pdf": ("doc.richtext.fill", 0xE5534B),
        "lock": ("lock.fill", 0x8C93A1), "proto": ("p.square.fill", 0x3BA99C), "rb": ("r.square.fill", 0xCC342D), "php": ("p.square.fill", 0x7377AD),
    ]

    var body: some View {
        let ext = (path as NSString).pathExtension.lowercased()
        let entry = Self.table[ext] ?? ("doc.fill", 0x8C93A1)
        Image(systemName: entry.0)
            .font(.ui(size: size))
            .foregroundStyle(Color(NSColor(hex: entry.1)))
            .frame(width: UI.s(size + 5), height: UI.s(size + 4))
    }

    /// The same, large, for a file or a folder that is dragged. The icons Finder shows come from a service of macOS that can be slow
    /// to answer, and a click that slips a little would have the window wait for it (#207).
    static func picture(of url: URL) -> NSImage {
        let entry = url.hasDirectoryPath ? ("folder.fill", 0x7C9CCB) : table[url.pathExtension.lowercased()] ?? ("doc.fill", 0x8C93A1)
        guard let shape = NSImage(systemSymbolName: entry.0, accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 24, weight: .regular)) else { return NSImage() }
        let color = NSColor(hex: entry.1)
        // Its shape filled with the color, as in the lists: given a color of its own to draw with, the letter of an icon like
        // Kotlin's got that color as well, and only a square was left.
        return NSImage(size: shape.size, flipped: false) { bounds in
            shape.draw(in: bounds)
            color.set()
            bounds.fill(using: .sourceAtop)
            return true
        }
    }
}

// MARK: - Dividers

/// What a divider resizes: columns sit side by side and are dragged left and right, rows are dragged up and down.
enum ResizeAxis {
    case columns, rows

    var cursor: NSCursor {
        if #available(macOS 15.0, *) { return self == .columns ? .columnResize : .rowResize }
        return self == .columns ? .resizeLeftRight : .resizeUpDown
    }
}

extension View {
    /// Asks SwiftUI for the system's resize pointer over this view (macOS 15 and later).
    @ViewBuilder
    func resizePointer(_ axis: ResizeAxis) -> some View {
        if #available(macOS 15.0, *) {
            pointerStyle(axis == .columns ? .columnResize : .rowResize)
        } else {
            self
        }
    }
}

/// The part of a divider that takes the mouse. It is an AppKit view on purpose: a cursor rect is the
/// pointer mechanism that holds inside a hosting view (the terminal's and the diff's I-beam rely on it too),
/// whereas SwiftUI puts the arrow back over a cursor pushed from `onHover`.
private struct GripArea: NSViewRepresentable {
    var axis: ResizeAxis
    var onHover: (Bool) -> Void
    var onDrag: (CGFloat?) -> Void
    var onDoubleClick: (() -> Void)?

    func makeNSView(context: Context) -> GripView { GripView() }

    func updateNSView(_ view: GripView, context: Context) {
        if view.axis != axis {
            view.axis = axis
            view.window?.invalidateCursorRects(for: view)
        }
        view.onHover = onHover
        view.onDrag = onDrag
        view.onDoubleClick = onDoubleClick
    }

    final class GripView: NSView {
        var axis = ResizeAxis.columns
        var onHover: ((Bool) -> Void)?
        var onDrag: ((CGFloat?) -> Void)?
        var onDoubleClick: (() -> Void)?
        private var origin: NSPoint?

        override var mouseDownCanMoveWindow: Bool { false }
        /// A divider can be dragged straight away in a window that is not active yet.
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

        override func resetCursorRects() {
            addCursorRect(bounds, cursor: axis.cursor)
        }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            trackingAreas.forEach(removeTrackingArea)
            addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .cursorUpdate, .activeInActiveApp, .inVisibleRect],
                                           owner: self))
        }

        override func cursorUpdate(with event: NSEvent) { axis.cursor.set() }
        override func mouseEntered(with event: NSEvent) { onHover?(true) }
        override func mouseExited(with event: NSEvent) { if origin == nil { onHover?(false) } }

        override func mouseDown(with event: NSEvent) {
            if event.clickCount == 2, let onDoubleClick {
                onDoubleClick()
                return
            }
            origin = event.locationInWindow
            axis.cursor.set()
        }

        override func mouseDragged(with event: NSEvent) {
            guard let origin else { return }
            // The pointer can outrun a divider that has reached its limit; keep its shape until the button is up.
            axis.cursor.set()
            let now = event.locationInWindow
            // Measured the way layout runs: rightwards and downwards (window coordinates grow upwards).
            onDrag?(axis == .columns ? now.x - origin.x : origin.y - now.y)
        }

        override func mouseUp(with event: NSEvent) {
            guard origin != nil else { return }
            origin = nil
            onDrag?(nil)
            onHover?(bounds.contains(convert(event.locationInWindow, from: nil)))
            window?.invalidateCursorRects(for: self)
        }
    }
}

/// The line between two panels: a hairline that lights up, a wider invisible strip to grab, and the resize pointer.
struct DividerGrip: View {
    var axis: ResizeAxis
    var color = Color.difBorder
    /// The drag's translation along the axis since it began, or nil once it has ended.
    var onDrag: (CGFloat?) -> Void
    /// A double-click on the divider, where it puts something back (nil: a double-click is two clicks).
    var onDoubleClick: (() -> Void)? = nil
    @State private var hovering = false
    @State private var dragging = false

    static let grabWidth: CGFloat = 9

    var body: some View {
        let lit = hovering || dragging
        Rectangle()
            .fill(color)
            .frame(width: axis == .columns ? 1 : nil, height: axis == .rows ? 1 : nil)
            .overlay(
                Rectangle()
                    .fill(lit ? Color.difAccent.opacity(0.6) : Color.clear)
                    .frame(width: axis == .columns ? 3 : nil, height: axis == .rows ? 3 : nil)
                    .allowsHitTesting(false)
            )
            .overlay(
                GripArea(axis: axis, onHover: { hovering = $0 }, onDrag: { translation in
                    dragging = translation != nil
                    onDrag(translation)
                }, onDoubleClick: onDoubleClick)
                .frame(width: axis == .columns ? Self.grabWidth : nil, height: axis == .rows ? Self.grabWidth : nil)
                .resizePointer(axis)
            )
            .zIndex(1)
    }
}

/// A draggable divider that sets the width of the panel on its left.
struct ResizeHandle: View {
    @Binding var width: Double
    var range: ClosedRange<Double>
    var onEnd: () -> Void = {}
    var color = Color.difBorder
    /// A double-click on the divider, where it puts the width back (nil: a double-click is two clicks).
    var onDoubleClick: (() -> Void)? = nil
    @State private var startWidth: Double?

    var body: some View {
        DividerGrip(axis: .columns, color: color, onDrag: { translation in
            guard let translation else {
                startWidth = nil
                onEnd()
                return
            }
            let base = startWidth ?? width
            if startWidth == nil { startWidth = width }
            width = min(range.upperBound, max(range.lowerBound, base + translation))
        }, onDoubleClick: onDoubleClick)
    }
}

/// A draggable divider that sets the height of the panel below it.
struct HorizontalResizeHandle: View {
    @Binding var height: Double
    var range: ClosedRange<Double>
    var onEnd: () -> Void = {}
    /// A double-click on the divider, where it puts the height back (nil: a double-click is two clicks).
    var onDoubleClick: (() -> Void)? = nil
    @State private var startHeight: Double?

    var body: some View {
        DividerGrip(axis: .rows, color: .difHairline, onDrag: { translation in
            guard let translation else {
                startHeight = nil
                onEnd()
                return
            }
            let base = startHeight ?? height
            if startHeight == nil { startHeight = height }
            height = min(range.upperBound, max(range.lowerBound, base - translation))
        }, onDoubleClick: onDoubleClick)
    }
}

/// A list as tall as its rows, up to `most`, and shorter where the window has less room for it.
struct AsTallAsItsRows: Layout {
    var most: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let list = subviews.first else { return .zero }
        let rows = list.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
        return CGSize(width: proposal.width ?? rows.width, height: min(rows.height, most, proposal.height ?? .infinity))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// Section caption used above lists.
struct SectionLabel: View {
    var text: String
    var body: some View {
        Text(text.uppercased())
            .font(.ui(size: 10.5, weight: .semibold))
            .kerning(0.6)
            .foregroundStyle(Color.difText3)
    }
}

extension View {
    /// The floating-panel look shared by every popup.
    func popupPanel(cornerRadius: CGFloat = 14) -> some View {
        self
            .background(VisualEffect(material: .popover, blending: .withinWindow))
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).strokeBorder(Color.difHairline, lineWidth: 1))
            .shadow(color: .black.opacity(0.35), radius: 30, y: 14)
    }
}
