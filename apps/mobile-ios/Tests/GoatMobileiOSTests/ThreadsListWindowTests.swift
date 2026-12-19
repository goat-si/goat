import XCTest
@testable import GoatMobileiOSCore

/// R7-07: RN's Home window (`projectThreadWindow.ts`): page 1 lists `THREAD_LIST_V2_SETTLED_INITIAL_COUNT` (10)
/// ordinary rows, idle and expanded-settled together in host order; pinned, active and queued rows never hide.
final class ThreadsListWindowTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func layout(_ threads: [ThreadSummary], _ lifecycles: [String: ThreadListLifecycle] = [:],
                        configure: (inout ThreadListPartitionInput) -> Void = { _ in }) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = F.snapshot(lifecycles)
        input.now = F.now
        configure(&input)
        return ThreadListPartition.build(input)
    }

    func testPageOneListsTenOrdinaryRowsAndCountsTheRest() {
        let threads = (0..<15).map { F.thread("t\($0)") }
        let result = layout(threads)
        XCTAssertEqual(result.rows.map(\.id), (0..<10).map { "t\($0)" })
        XCTAssertEqual(result.hiddenIdleCount, 5)
        XCTAssertEqual(result.idleCount, 15)
    }

    func testPinnedActiveAndQueuedRowsNeverHide() {
        var threads = (0..<12).map { F.thread("t\($0)") }
        threads.append(F.thread("pin", pinned: true))
        threads.append(F.thread("run", runState: .running))
        threads.append(F.thread("queued"))
        let result = layout(threads, ["queued": ThreadListLifecycle(hasQueuedSend: true)])
        let ids = Set(result.rows.map(\.id))
        XCTAssertTrue(ids.isSuperset(of: ["pin", "run", "queued"]))
        XCTAssertEqual(result.hiddenIdleCount, 2)
    }

    func testUnreadPriorityRowsCountTowardTheWindow() {
        let threads = (0..<10).map { F.thread("t\($0)") } + [F.thread("late-unread", unread: 1)]
        let result = layout(threads)
        XCTAssertFalse(result.rows.contains { $0.id == "late-unread" })
        XCTAssertEqual(result.hiddenIdleCount, 1)
    }

    func testExpandedSettledShelfSharesTheWindowInHostOrder() {
        let threads = (0..<8).map { F.thread("s\($0)") } + (0..<8).map { F.thread("i\($0)") }
        let settled = Dictionary(uniqueKeysWithValues: (0..<8).map { ("s\($0)", ThreadListLifecycle(settled: true)) })
        let collapsed = layout(threads, settled)
        XCTAssertEqual(collapsed.hiddenIdleCount, 0, "a collapsed Settled shelf takes no window rows")
        let expanded = layout(threads, settled) { $0.preferences.settledShelfExpanded = true }
        XCTAssertEqual(expanded.rows.filter { $0.variant == .slim }.map(\.id), (0..<8).map { "s\($0)" })
        XCTAssertEqual(expanded.rows.filter { $0.variant == .card }.map(\.id), ["i0", "i1"])
        XCTAssertEqual(expanded.hiddenIdleCount, 6)
        XCTAssertEqual(expanded.hiddenSettledCount, 0)
    }

    func testTheSelectedThreadStaysVisibleBeyondTheWindow() {
        let threads = (0..<12).map { F.thread("t\($0)") }
        let result = layout(threads) { $0.selectedThreadID = "t11" }
        XCTAssertTrue(result.rows.contains { $0.id == "t11" })
        XCTAssertEqual(result.hiddenIdleCount, 1)
    }

    func testEachShowMoreAddsTwentyRows() {
        let threads = (0..<40).map { F.thread("t\($0)") }
        XCTAssertEqual(layout(threads) { $0.pageLimit = 30 }.rows.count, 30)
    }
}
