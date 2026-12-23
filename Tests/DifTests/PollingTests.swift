import XCTest
@testable import DifKit

/// How often repositories on other computers are looked at. The same cases as in `polling.rs`.
final class PollingTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000_000)
    private let server = SSHTarget(user: nil, host: "server", port: nil)
    private let other = SSHTarget(user: "me", host: "other", port: nil)

    /// One last read `ago` seconds ago.
    private func one(_ computer: SSHTarget, _ ago: TimeInterval, isOnScreen: Bool = false) -> Polling.Repository {
        .init(computer: computer, isOnScreen: isOnScreen, last: now.addingTimeInterval(-ago))
    }

    private func check(_ list: [Polling.Repository], isActive: Bool = true, due: [Int], next: TimeInterval?, line: UInt = #line) {
        let plan = Polling.plan(list, now: now, isActive: isActive)
        XCTAssertEqual(plan.due, due, line: line)
        XCTAssertEqual(plan.next?.timeIntervalSince(now), next, line: line)
    }

    func testTheOneOnScreenIsLookedAtMoreOften() {
        check([], due: [], next: nil)
        // Every 5 seconds and every 15.
        check([one(server, 14), one(server, 4, isOnScreen: true)], due: [], next: 1)
        check([one(server, 15), one(server, 3, isOnScreen: true)], due: [0], next: 2)
        check([one(server, 6), one(server, 5, isOnScreen: true)], due: [1], next: 9)
        // Behind another app, all of them every 15.
        check([one(server, 6), one(server, 5, isOnScreen: true)], isActive: false, due: [], next: 9)
        check([one(server, 15), one(server, 15, isOnScreen: true)], isActive: false, due: [1, 0], next: nil)
    }

    func testManyOnOneComputerTakeTurns() {
        // Thirty there: every 30 seconds, one a second in all. Those elsewhere keep their pace.
        var list = (0..<30).map { one(server, TimeInterval($0)) } + [one(other, 15)]
        check(list, due: [30], next: 1)
        list[29].last = now.addingTimeInterval(-30)
        check(list, due: [29, 30], next: 2)

        // All of them due: the one on screen, then the one that has waited longest; the others when a look ends.
        for index in list.indices { list[index].last = now.addingTimeInterval(-100 - TimeInterval(index)) }
        list[3].isOnScreen = true
        check(list, due: [3, 30, 29], next: nil)
        list[3].isBusy = true
        list[29].isBusy = true
        check(list, due: [30], next: nil)
        list[29].isBusy = false
        list[29].last = now
        check(list, due: [30, 28], next: 30)
    }
}
