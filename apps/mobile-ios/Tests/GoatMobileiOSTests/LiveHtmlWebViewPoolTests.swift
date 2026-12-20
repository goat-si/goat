import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
private final class FakeWebViewPoolScheduler: LiveHtmlWebViewPoolScheduler {
    @MainActor
    final class Handle: LiveHtmlWebViewPoolCancellable {
        var isCancelled = false
        func cancel() { isCancelled = true }
    }

    private struct DelayedEntry {
        let id: Int
        let fireAt: Duration
        let handle: Handle
        let action: @MainActor @Sendable () -> Void
    }

    private struct TurnEntry {
        let handle: Handle
        let action: @MainActor @Sendable () -> Void
    }

    private var now: Duration = .zero
    private var nextID = 0
    private var delayed: [DelayedEntry] = []
    private var turns: [TurnEntry] = []

    var pendingDelayedCount: Int { delayed.filter { !$0.handle.isCancelled }.count }
    var pendingTurnCount: Int { turns.filter { !$0.handle.isCancelled }.count }

    func schedule(after delay: Duration, _ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable {
        nextID += 1
        let handle = Handle()
        delayed.append(DelayedEntry(id: nextID, fireAt: now + delay, handle: handle, action: action))
        return handle
    }

    func scheduleNextTurn(_ action: @escaping @MainActor @Sendable () -> Void) -> any LiveHtmlWebViewPoolCancellable {
        let handle = Handle()
        turns.append(TurnEntry(handle: handle, action: action))
        return handle
    }

    func advance(by delta: Duration) {
        let target = now + delta
        while true {
            let due = delayed
                .filter { !$0.handle.isCancelled && $0.fireAt <= target }
                .sorted { ($0.fireAt, $0.id) < ($1.fireAt, $1.id) }
            guard let next = due.first else { break }
            delayed.removeAll { $0.id == next.id }
            now = next.fireAt
            next.action()
        }
        now = target
        delayed.removeAll { $0.handle.isCancelled }
    }

    @discardableResult
    func runNextTurn() -> Bool {
        while !turns.isEmpty {
            let entry = turns.removeFirst()
            if !entry.handle.isCancelled {
                entry.action()
                return true
            }
        }
        return false
    }

    func drainTurns(limit: Int = 16) -> Int {
        var ran = 0
        while ran < limit, runNextTurn() {
            ran += 1
        }
        return ran
    }
}

/// P17C-11: scroll-back 120 ms debounced restore and staggered foreground restore (one slot per main run-loop turn).
@MainActor
final class LiveHtmlWebViewPoolTests: XCTestCase {
    func testPausedHolderReacquiresAfter120msDebounceWhenVisible() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)
        let hA = UUID(), hB = UUID(), hC = UUID()

        pool.acquire(slotID: "a", holder: hA)
        pool.acquire(slotID: "b", holder: hB)
        pool.acquire(slotID: "c", holder: hC)
        XCTAssertEqual(pool.activeSlotIDs, ["b", "c"], "cap 2 evicts slot a")

        pool.reportVisibility(slotID: "a", holder: hA, isVisible: false)
        pool.reportVisibility(slotID: "a", holder: hA, isVisible: true)

        scheduler.advance(by: .milliseconds(119))
        XCTAssertFalse(pool.isActive(slotID: "a"), "must stay paused before the 120 ms debounce elapses")

        scheduler.advance(by: .milliseconds(1))
        XCTAssertTrue(pool.isActive(slotID: "a"), "must re-acquire after 120 ms")
        XCTAssertEqual(pool.activeSlotIDs, ["c", "a"])
    }

    func testVisibilityDebounceCancelsWhenHiddenAgainBefore120ms() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)
        let hA = UUID(), hB = UUID(), hC = UUID()

        pool.acquire(slotID: "a", holder: hA)
        pool.acquire(slotID: "b", holder: hB)
        pool.acquire(slotID: "c", holder: hC)

        pool.reportVisibility(slotID: "a", holder: hA, isVisible: true)
        scheduler.advance(by: .milliseconds(60))
        pool.reportVisibility(slotID: "a", holder: hA, isVisible: false)
        scheduler.advance(by: .milliseconds(200))

        XCTAssertFalse(pool.isActive(slotID: "a"), "hiding again before 120 ms cancels re-acquire")
        XCTAssertEqual(pool.activeSlotIDs, ["b", "c"])
    }

    func testVisibilityDebounceCancelsOnReleaseAndBackground() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)
        let hA = UUID(), hB = UUID(), hC = UUID()

        pool.acquire(slotID: "a", holder: hA)
        pool.acquire(slotID: "b", holder: hB)
        pool.acquire(slotID: "c", holder: hC)

        pool.reportVisibility(slotID: "a", holder: hA, isVisible: true)
        scheduler.advance(by: .milliseconds(50))
        pool.release(slotID: "a", holder: hA)
        scheduler.advance(by: .milliseconds(200))
        XCTAssertFalse(pool.isActive(slotID: "a"), "releasing a holder cancels its pending visibility restore")

        // Backgrounding cancels pending visibility restore for another paused holder.
        let hD = UUID()
        pool.acquire(slotID: "d", holder: hD)
        XCTAssertFalse(pool.isActive(slotID: "b"))
        pool.reportVisibility(slotID: "b", holder: hB, isVisible: true)
        scheduler.advance(by: .milliseconds(50))
        pool.transition(to: .background)
        scheduler.advance(by: .milliseconds(200))
        XCTAssertTrue(pool.activeSlotIDs.isEmpty, "nothing restores while in background")
    }

    func testVisibilityReportWhileBackgroundedDoesNotMountUntilForeground() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)
        let hA = UUID()

        pool.acquire(slotID: "a", holder: hA)
        pool.transition(to: .background)
        pool.reportVisibility(slotID: "a", holder: hA, isVisible: true)
        scheduler.advance(by: .milliseconds(300))

        XCTAssertTrue(pool.activeSlotIDs.isEmpty)
        XCTAssertEqual(scheduler.pendingDelayedCount, 0)
    }

    func testForegroundRestoreMountsOneSlotPerMainRunLoopTurn() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)

        pool.acquire(slotID: "a")
        pool.acquire(slotID: "b")
        pool.transition(to: .background)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)

        pool.beginForegroundRestore()
        XCTAssertEqual(pool.poolState, .normal)
        XCTAssertEqual(pool.activeSlotIDs, ["b"], "first turn restores only the most-recently-used slot")
        XCTAssertEqual(scheduler.pendingTurnCount, 1)

        XCTAssertTrue(scheduler.runNextTurn())
        XCTAssertEqual(pool.activeSlotIDs, ["a", "b"], "second turn restores the next slot up to normal cap")
        XCTAssertEqual(scheduler.pendingTurnCount, 0)
    }

    func testWebViewPoolLifecycleStaggersForegroundRestoreOnActive() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)

        pool.acquire(slotID: "a")
        pool.acquire(slotID: "b")
        WebViewPoolLifecycle.handleScenePhase(.background, pool: pool)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)

        WebViewPoolLifecycle.handleScenePhase(.active, pool: pool)
        XCTAssertEqual(pool.activeSlotIDs, ["b"], "lifecycle active transition must stagger restore one slot per turn")
        XCTAssertEqual(scheduler.drainTurns(), 1)
        XCTAssertEqual(pool.activeSlotIDs, ["a", "b"])
    }

    func testForegroundRestoreCancelsOnBackgroundOrMemoryWarningMidStagger() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)

        pool.acquire(slotID: "a")
        pool.acquire(slotID: "b")
        pool.transition(to: .background)
        pool.beginForegroundRestore()
        XCTAssertEqual(pool.activeSlotIDs, ["b"])

        // Returning to background mid-stagger cancels remaining turns.
        pool.transition(to: .background)
        XCTAssertEqual(scheduler.drainTurns(), 0)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)

        // Memory warning mid-stagger caps at 1 and cancels the second slot's turn.
        pool.beginForegroundRestore()
        XCTAssertEqual(pool.activeSlotIDs, ["b"])
        pool.transition(to: .memoryWarning)
        XCTAssertEqual(scheduler.drainTurns(), 0)
        XCTAssertEqual(pool.activeSlotIDs, ["b"])
        XCTAssertEqual(pool.poolState, .memoryWarning)
    }

    func testForegroundRestoreSkipsHiddenHolders() {
        let scheduler = FakeWebViewPoolScheduler()
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: scheduler)
        let hA = UUID(), hB = UUID()

        pool.acquire(slotID: "a", holder: hA)
        pool.acquire(slotID: "b", holder: hB)
        pool.reportVisibility(slotID: "a", holder: hA, isVisible: false)

        pool.transition(to: .background)
        pool.beginForegroundRestore()
        _ = scheduler.drainTurns()

        XCTAssertEqual(pool.activeSlotIDs, ["b"], "offscreen holder must not restore until visible again")
    }

    // MARK: - #6703 review P3 holder release tightening

    func testUnknownHolderCannotReleaseSlotAcquiredWithoutHolderOrWithDifferentHolder() {
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: FakeWebViewPoolScheduler())
        let stranger = UUID()

        pool.acquire(slotID: "solo")
        pool.release(slotID: "solo", holder: stranger)
        XCTAssertTrue(pool.isActive(slotID: "solo"), "an unknown holder must not release a slot acquired via one-argument acquire")

        let owner = UUID()
        pool.acquire(slotID: "owned", holder: owner)
        pool.release(slotID: "owned", holder: stranger)
        XCTAssertTrue(pool.isActive(slotID: "owned"), "an unknown holder must not release another holder's slot")

        pool.release(slotID: "owned", holder: owner)
        XCTAssertFalse(pool.isActive(slotID: "owned"), "releasing the real holder still frees the slot")
    }

    func testOneArgumentReleaseClearsTrackedHolders() {
        let pool = LiveHtmlWebViewPoolCoordinator(scheduler: FakeWebViewPoolScheduler())
        let first = UUID(), second = UUID()

        pool.acquire(slotID: "slot", holder: first)
        pool.release(slotID: "slot")
        XCTAssertFalse(pool.isActive(slotID: "slot"))

        pool.acquire(slotID: "slot", holder: second)
        XCTAssertTrue(pool.isActive(slotID: "slot"))

        pool.release(slotID: "slot", holder: second)
        XCTAssertFalse(pool.isActive(slotID: "slot"), "one-argument release must clear stale holders so the next holder can release cleanly")

        pool.transition(to: .background)
        pool.transition(to: .normal)
        XCTAssertTrue(pool.activeSlotIDs.isEmpty)
    }
}
