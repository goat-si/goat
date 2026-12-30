import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A clock the test moves by hand; timers fire in order as it passes them.
@MainActor
final class ManualFocusClock: ThreadFocusClock {
    private(set) var now = Date(timeIntervalSince1970: 1_000)
    private var timers: [(fireAt: Date, id: Int, action: @MainActor () -> Void)] = []
    private var nextID = 0

    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) -> ThreadFocusTimer {
        nextID += 1
        let id = nextID
        timers.append((now.addingTimeInterval(seconds), id, action))
        return ThreadFocusTimer { [weak self] in self?.timers.removeAll { $0.id == id } }
    }

    func advance(by seconds: TimeInterval) {
        let target = now.addingTimeInterval(seconds)
        // Only `Date.<`: the macOS 27.2 / iOS 27 runtime lacks `Date.<=` and `Date.>=` (TrunkDateComparisonTests).
        while let next = timers.filter({ !(target < $0.fireAt) }).min(by: { $0.fireAt < $1.fireAt }) {
            timers.removeAll { $0.id == next.id }
            now = next.fireAt
            next.action()
        }
        now = target
    }
}
