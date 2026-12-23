import AppKit
import Foundation

/// Looks again, every few seconds, at the repositories on other computers (#13): nothing tells of changes there.
///
/// The one on screen is looked at often enough to follow an agent at work (no more often than the others while another
/// app is in front), the others for their counts in the list. Work trees make it easy to have dozens of repositories on
/// one computer (#166): there the others are looked at about one a second in all, so each of them less often, and never
/// over all of its connections at once, so that what the user opens does not wait in line.
///
/// The Windows and Linux versions do the same in `polling.rs`.
enum Polling {
    /// How many repositories of one computer are looked at at the same time: one of its connections stays free.
    static let looksAtOnce = SSH.maxSessions - 1

    /// A repository on another computer, as its next look is planned.
    struct Repository {
        let computer: SSHTarget
        var isOnScreen = false
        /// Being read now.
        var isBusy = false
        /// When it was last read.
        var last: Date
    }

    /// Which of `list` to look at now, and when the next one is due after those. One that is due but has to wait for its
    /// turn has no time: the look that ends before it asks again.
    static func plan(_ list: [Repository], now: Date, isActive: Bool) -> (due: [Int], next: Date?) {
        var listed: [SSHTarget: Int] = [:], busy: [SSHTarget: Int] = [:]
        for repository in list {
            listed[repository.computer, default: 0] += 1
            if repository.isBusy { busy[repository.computer, default: 0] += 1 }
        }
        var due: [Int] = []
        var next: Date?
        for (index, repository) in list.enumerated() where !repository.isBusy {
            let every = repository.isOnScreen ? (isActive ? 5 : 15) : max(listed[repository.computer] ?? 0, 15)
            let at = repository.last.addingTimeInterval(TimeInterval(every))
            if at <= now { due.append(index) } else { next = min(next ?? at, at) }
        }
        // The one on screen first, then the one that has waited longest.
        due.sort { a, b in
            if list[a].isOnScreen != list[b].isOnScreen { return list[a].isOnScreen }
            return (list[a].last, a) < (list[b].last, b)
        }
        due = due.filter { index in
            guard busy[list[index].computer, default: 0] < looksAtOnce else { return false }
            busy[list[index].computer, default: 0] += 1
            return true
        }
        return (due, next)
    }
}

extension AppStore {
    /// Looks at the repositories on other computers that are due, and comes back when the next one is. Asked at the end
    /// of every look, and when the window comes in sight or the app to the front.
    func pollRepositories() {
        pollTimer?.invalidate()
        pollTimer = nil
        guard isWindowVisible else { return }
        let polled = projects.compactMap { project in project.polled(isOnScreen: project.id == selectedProjectID).map { (project, $0) } }
        guard !polled.isEmpty else { return }
        let plan = Polling.plan(polled.map(\.1), now: Date(), isActive: countsAsInFront || NSApp?.isActive ?? true)
        plan.due.forEach { polled[$0].0.refresh() }
        guard let next = plan.next else { return }
        let timer = Timer(timeInterval: max(next.timeIntervalSinceNow, 0.1), repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.pollRepositories() }
        }
        timer.tolerance = 0.5
        RunLoop.main.add(timer, forMode: .common)
        pollTimer = timer
    }
}
