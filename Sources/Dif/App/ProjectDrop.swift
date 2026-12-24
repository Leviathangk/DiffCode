import CoreGraphics
import Foundation

/// Where a project or a group dragged in the projects' list goes: among the others, across the divider above the less used
/// (#64), into a group or out of one (#180).
struct ProjectDrop: Equatable {
    /// The group it goes in; nil for none.
    var group: Int?
    /// The project it goes before; nil: the end of the group, or of its part of the list.
    var before: UUID?
    /// Below the divider.
    var aside = false
    /// The line that shows the place, in the list's content. Without one, the group's row is lit, or the divider.
    var line: CGFloat?

    var isOnDivider: Bool { line == nil && group == nil }

    /// What a row of the list is to a drop.
    enum Spot: Equatable {
        /// A group's own row: which group, and the first project in it.
        case group(Int, first: UUID)
        /// A project's, and the group it is in.
        case project(UUID, group: Int?)
        /// One under a project.
        case under

        /// The project a drop above the row goes before.
        var first: UUID? {
            switch self {
            case .group(_, let id), .project(let id, _): return id
            case .under: return nil
            }
        }

        var isTopLevel: Bool {
            switch self {
            case .group, .project(_, nil): return true
            case .project, .under: return false
            }
        }
    }

    /// The rows' places in the list's content.
    struct Rows {
        struct Slot {
            var top: CGFloat
            /// Below the divider.
            var aside: Bool
            var spot: Spot
        }

        var slots: [Slot] = []
        /// A row's height, and the room between two.
        var height: CGFloat
        var spacing: CGFloat
        /// The top of the divider, and whether what is below it is folded away: then the first project there.
        var divider: CGFloat?
        var folded = false
        var firstAside: UUID?
        /// Below the last row.
        var end: CGFloat = 0

        /// Where a drop at `y` goes: before the row whose upper half it is in, after the one whose lower half it is in, and
        /// in the group that one is in if it `takes` what is dragged; onto a group's row, at the group's end. Past the last
        /// row it is in no group. A group dragged goes in none, and past the others whole.
        func drop(at y: CGFloat, takes: (Int) -> Bool) -> ProjectDrop {
            let aside = divider.map { y >= $0 } ?? false
            let part = slots.filter { $0.aside == aside }
            if aside, folded || part.isEmpty { return ProjectDrop(before: folded ? firstAside : nil, aside: true) }
            let end = aside ? self.end : (divider ?? self.end)
            // In `group`, before the project of the row `at`, or at the end of the list or its part.
            func before(_ at: Int?, in group: Int? = nil) -> ProjectDrop {
                ProjectDrop(group: group, before: at.flatMap { part[$0].spot.first }, aside: aside,
                            line: (at.map { part[$0].top } ?? end) - spacing / 2)
            }
            guard let i = part.lastIndex(where: { $0.top <= y }) else { return before(part.isEmpty ? nil : 0) }
            let deep = (y - part[i].top) / height
            // Past the last row, or nearly: out of the group that one is in.
            if i + 1 == part.count, deep > 0.75 { return before(nil) }
            let rest = part.indices.dropFirst(i + 1)
            func after(in group: Int) -> ProjectDrop {
                let next = rest.first { part[$0].spot != .under }
                var drop = before(next, in: group)
                if let next, case .project(_, group) = part[next].spot { return drop }
                drop.before = nil
                return drop
            }
            let next = rest.first { part[$0].spot.isTopLevel }
            switch part[i].spot {
            case .group(let group, _) where takes(group) && deep >= 0.25:
                return ProjectDrop(group: group, aside: aside)
            case .project(_, let group?) where takes(group):
                return deep < 0.5 ? before(i, in: group) : after(in: group)
            case .under:
                if case .project(_, let group?) = part[..<i].last(where: { $0.spot != .under })?.spot, takes(group) { return after(in: group) }
                return before(next)
            case let spot:
                return before(spot.isTopLevel && deep < 0.5 ? i : next)
            }
        }
    }
}
