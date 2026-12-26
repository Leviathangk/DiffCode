import Foundation

/// How the two halves of a split lie: side by side, or one above the other.
enum PaneAxis: String {
    case row, column
}

enum PaneDirection {
    case left, right, up, down
}

/// How a terminal tab is divided into panes (#121): one pane, or two halves that may be divided again, either way.
indirect enum PaneTree<ID: Equatable>: Equatable {
    case pane(ID)
    /// The first half is the left or the upper one; `ratio` is its share of the room both have.
    case split(PaneAxis, ratio: Double, PaneTree, PaneTree)

    /// Every pane, from the left and the top.
    var panes: [ID] {
        switch self {
        case .pane(let id): return [id]
        case .split(_, _, let first, let second): return first.panes + second.panes
        }
    }

    var isSplit: Bool {
        if case .split = self { return true }
        return false
    }

    func contains(_ id: ID) -> Bool { panes.contains(id) }

    func map<Other: Equatable>(_ transform: (ID) -> Other) -> PaneTree<Other> {
        switch self {
        case .pane(let id): return .pane(transform(id))
        case .split(let axis, let ratio, let first, let second):
            return .split(axis, ratio: ratio, first.map(transform), second.map(transform))
        }
    }

    /// Divides the pane `id` in two equal halves, `new` to its right or below it.
    func splitting(_ id: ID, _ axis: PaneAxis, with new: ID) -> PaneTree {
        switch self {
        case .pane(let own): return own == id ? .split(axis, ratio: 0.5, self, .pane(new)) : self
        case .split(let own, let ratio, let first, let second):
            return .split(own, ratio: ratio, first.splitting(id, axis, with: new), second.splitting(id, axis, with: new))
        }
    }

    /// Takes the pane `id` away; the half beside it gets its room, and `next` is the pane there that was nearest. nil when
    /// the tree is that pane alone, or has no such pane.
    func removing(_ id: ID) -> (tree: PaneTree, next: ID)? {
        guard case .split(let axis, let ratio, let first, let second) = self else { return nil }
        if first == .pane(id) { return second.panes.first.map { (second, $0) } }
        if second == .pane(id) { return first.panes.last.map { (first, $0) } }
        if let rest = first.removing(id) { return (.split(axis, ratio: ratio, rest.tree, second), rest.next) }
        if let rest = second.removing(id) { return (.split(axis, ratio: ratio, first, rest.tree), rest.next) }
        return nil
    }

    /// Moves the divider of the split at `path` (false the first half, true the second, from the root).
    func settingRatio(_ ratio: Double, at path: ArraySlice<Bool>) -> PaneTree {
        guard case .split(let axis, let own, let first, let second) = self else { return self }
        guard let step = path.first else { return .split(axis, ratio: ratio, first, second) }
        let rest = path.dropFirst()
        return step ? .split(axis, ratio: own, first, second.settingRatio(ratio, at: rest))
                    : .split(axis, ratio: own, first.settingRatio(ratio, at: rest), second)
    }

    /// The pane `delta` places after `id`, around the ends.
    func pane(after id: ID, by delta: Int) -> ID? {
        let list = panes
        guard list.count > 1, let index = list.firstIndex(of: id) else { return nil }
        return list[((index + delta) % list.count + list.count) % list.count]
    }
}

// MARK: - Layout

/// Where the panes of a tab go, and the dividers between them.
struct PaneLayout<ID: Equatable> {
    /// The least a pane is given when a split is made or a divider dragged: a terminal this small still shows a few lines.
    static var minimum: CGSize { CGSize(width: 120, height: 60) }
    static var dividerWidth: CGFloat { 1 }

    struct Pane {
        var id: ID
        var frame: CGRect
    }

    struct Divider {
        /// The split it belongs to (see `PaneTree.settingRatio`).
        var path: [Bool]
        var axis: PaneAxis
        var line: CGRect
        /// How long the first half is, and how long both are together, along the axis.
        var length: CGFloat
        var room: CGFloat
        /// The least each half can be.
        var firstMinimum: CGFloat
        var secondMinimum: CGFloat

        /// The split's ratio once the divider is dragged from where it was (`start`) by `translation`. Where the halves have
        /// less room than both need, it stays.
        func ratio(from start: CGFloat, by translation: CGFloat) -> Double? {
            guard room > 0, room >= firstMinimum + secondMinimum else { return nil }
            return Double(min(room - secondMinimum, max(firstMinimum, start + translation)) / room)
        }
    }

    private(set) var panes: [Pane] = []
    private(set) var dividers: [Divider] = []

    init(_ tree: PaneTree<ID>, in rect: CGRect) {
        place(tree, in: rect, path: [])
    }

    private mutating func place(_ tree: PaneTree<ID>, in rect: CGRect, path: [Bool]) {
        guard case .split(let axis, let ratio, let first, let second) = tree else {
            if case .pane(let id) = tree { panes.append(Pane(id: id, frame: rect)) }
            return
        }
        let row = axis == .row
        let room = max(0, (row ? rect.width : rect.height) - Self.dividerWidth)
        let length = min(room, max(0, (room * ratio).rounded()))
        let (one, line, two): (CGRect, CGRect, CGRect)
        if row {
            one = CGRect(x: rect.minX, y: rect.minY, width: length, height: rect.height)
            line = CGRect(x: one.maxX, y: rect.minY, width: Self.dividerWidth, height: rect.height)
            two = CGRect(x: line.maxX, y: rect.minY, width: room - length, height: rect.height)
        } else {
            one = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: length)
            line = CGRect(x: rect.minX, y: one.maxY, width: rect.width, height: Self.dividerWidth)
            two = CGRect(x: rect.minX, y: line.maxY, width: rect.width, height: room - length)
        }
        dividers.append(Divider(path: path, axis: axis, line: line, length: length, room: room,
                                firstMinimum: Self.least(first, along: axis), secondMinimum: Self.least(second, along: axis)))
        place(first, in: one, path: path + [false])
        place(second, in: two, path: path + [true])
    }

    /// The least room a part of the tree needs along an axis.
    private static func least(_ tree: PaneTree<ID>, along axis: PaneAxis) -> CGFloat {
        guard case .split(let own, _, let first, let second) = tree else { return axis == .row ? minimum.width : minimum.height }
        let one = least(first, along: axis), two = least(second, along: axis)
        return own == axis ? one + dividerWidth + two : max(one, two)
    }

    /// Whether a pane of this size can be divided.
    static func canSplit(_ size: CGSize, _ axis: PaneAxis) -> Bool {
        axis == .row ? size.width >= minimum.width * 2 + dividerWidth : size.height >= minimum.height * 2 + dividerWidth
    }

    /// The pane next to `id` on one side: the nearest there, and of several the one that shares the most of the edge.
    func neighbor(of id: ID, _ direction: PaneDirection) -> ID? {
        guard let from = panes.first(where: { $0.id == id })?.frame else { return nil }
        var best: (id: ID, distance: CGFloat, shared: CGFloat)?
        for pane in panes where pane.id != id {
            let frame = pane.frame
            let distance: CGFloat, shared: CGFloat
            switch direction {
            case .left: distance = from.minX - frame.maxX
            case .right: distance = frame.minX - from.maxX
            case .up: distance = from.minY - frame.maxY
            case .down: distance = frame.minY - from.maxY
            }
            switch direction {
            case .left, .right: shared = min(from.maxY, frame.maxY) - max(from.minY, frame.minY)
            case .up, .down: shared = min(from.maxX, frame.maxX) - max(from.minX, frame.minX)
            }
            guard distance >= 0, shared > 0 else { continue }
            if let best, best.distance < distance || (best.distance == distance && best.shared >= shared) { continue }
            best = (pane.id, distance, shared)
        }
        return best?.id
    }
}

// MARK: - Saving

extension PaneTree where ID == String {
    /// The tree as a list of words, a split before its two halves: "r0.5" side by side and "c0.25" one above the other, with
    /// the first half's share, and "=" before a pane's text.
    var encoded: [String] {
        switch self {
        case .pane(let text): return ["=" + text]
        case .split(let axis, let ratio, let first, let second):
            let share = (ratio * 10000).rounded() / 10000
            return ["\(axis == .row ? "r" : "c")\(share)"] + first.encoded + second.encoded
        }
    }

    /// Reads `encoded` back; nil for anything else.
    init?(encoded: [String]) {
        var rest = encoded[...]
        guard let tree = Self.read(&rest), rest.isEmpty else { return nil }
        self = tree
    }

    private static func read(_ words: inout ArraySlice<String>) -> PaneTree? {
        guard let word = words.popFirst(), let sign = word.first else { return nil }
        let text = String(word.dropFirst())
        if sign == "=" { return .pane(text) }
        guard sign == "r" || sign == "c", let ratio = Double(text), ratio > 0, ratio < 1,
              let first = read(&words), let second = read(&words) else { return nil }
        return .split(sign == "r" ? .row : .column, ratio: ratio, first, second)
    }
}
