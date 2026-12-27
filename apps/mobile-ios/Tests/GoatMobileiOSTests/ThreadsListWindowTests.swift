import XCTest
@testable import GoatMobileiOSCore

/// R7-07: RN's Home window (`projectThreadWindow.ts`): page 1 lists `THREAD_LIST_V2_SETTLED_INITIAL_COUNT` (10)
/// ordinary rows in host order on a machine that cannot settle threads; pinned, active and queued rows never hide. Where threads
/// can settle, web `ThreadSidebarList.tsx` lists every row above the Settled shelf, and the open shelf has ten rows of its own.
final class ThreadsListWindowTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func layout(_ threads: [ThreadSummary], _ lifecycles: [String: ThreadListLifecycle] = [:],
                        configure: (inout ThreadListPartitionInput) -> Void = { _ in }) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        // Only a machine that can settle threads has settled ones.
        input.lifecycle = F.snapshot(lifecycles, capabilities: lifecycles.values.contains(where: \.settled) ? F.fullCapabilities
            : F.fullCapabilities.subtracting(.settlement))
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

    private func settledAndIdle(settled: Int, idle: Int) -> ([ThreadSummary], [String: ThreadListLifecycle]) {
        ((0..<settled).map { F.thread("s\($0)") } + (0..<idle).map { F.thread("i\($0)") },
         Dictionary(uniqueKeysWithValues: (0..<settled).map { ("s\($0)", ThreadListLifecycle(settled: true)) } + (0..<idle).map { ("i\($0)", F.kept) }))
    }

    func testTheOpenShelfHasTenRowsOfItsOwnAndEveryRowAboveItIsListed() {
        let (threads, lifecycles) = settledAndIdle(settled: 36, idle: 15)
        let closed = layout(threads, lifecycles)
        XCTAssertEqual(closed.rows.map(\.id), (0..<15).map { "i\($0)" })
        XCTAssertEqual(closed.settledCount, 36)
        XCTAssertEqual(closed.hiddenIdleCount, 0)
        let open = layout(threads, lifecycles) { $0.preferences.settledShelfExpanded = true }
        XCTAssertEqual(open.rows.filter { $0.variant == .slim }.map(\.id), (0..<10).map { "s\($0)" })
        XCTAssertEqual(open.rows.filter { $0.variant == .card }.count, 15)
        XCTAssertEqual(open.hiddenSettledCount, 26)
    }

    func testShowMoreReachesTheOldestThreadOfTheShelf() {
        let (threads, lifecycles) = settledAndIdle(settled: 36, idle: 0)
        let shown = [10, 30, 50].map { limit in
            layout(threads, lifecycles) { $0.preferences.settledShelfExpanded = true; $0.pageLimit = limit }
        }
        XCTAssertEqual(shown.map(\.rows.count), [10, 30, 36])
        XCTAssertEqual(shown.map(\.hiddenSettledCount), [26, 6, 0])
        XCTAssertEqual(shown.last?.rows.last?.id, "s35")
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
