import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Which threads stand in the Threads shelf (web placeRoot, sidebarPartitionCache.ts), and its last row.
@MainActor
final class ThreadsShelfRuleTests: XCTestCase {
    private func thread(_ id: String, status: ThreadListStatus = .ready, unread: Int = 0, pinned: Bool = false, created: TimeInterval = 0, updated: TimeInterval = 0) -> ThreadSummary {
        var thread = ThreadSummary(
            id: id, title: id, projectName: "p", machineName: "m", previewText: "", runState: status.runState, unreadCount: unread, isPinned: pinned,
            machineID: "m", status: status, updatedAt: Date(timeIntervalSince1970: updated)
        )
        thread.createdAt = Date(timeIntervalSince1970: created)
        return thread
    }

    private func input(_ threads: [ThreadSummary], _ lifecycles: [String: ThreadListLifecycle] = [:], open: Bool = true, canSettle: Bool = true) -> ThreadListPartitionInput {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle.lifecycles = lifecycles
        input.lifecycle.capabilities = ["m": canSettle ? [.settlement, .snooze] : [.snooze]]
        input.preferences.settledShelfExpanded = open
        return input
    }

    private func shelf(_ layout: ThreadListLayout) -> [String] {
        guard let header = layout.items.firstIndex(where: { if case .shelfHeader(.settled, _, _) = $0 { true } else { false } }) else { return [] }
        return layout.items[header...].compactMap { if case .row(let row) = $0 { row.thread.id } else { nil } }
    }

    func testAnIdleThreadNobodySettledStandsInTheShelfAndAKeptOneAbove() {
        var kept = ThreadListLifecycle()
        kept.isKeptActive = true
        let layout = ThreadListPartition.build(input([thread("idle"), thread("kept"), thread("done"), thread("pinned", pinned: true)],
                                                     ["kept": kept, "done": ThreadListLifecycle(settled: true)]))
        XCTAssertEqual(Set(shelf(layout)), ["idle", "done"])
        XCTAssertEqual(layout.settledCount, 2, "the number has the ones nobody settled")
        XCTAssertEqual(layout.idleCount, 1)
        XCTAssertFalse(layout.items.contains(.threadsDivider), "one Threads title is enough")
    }

    func testARunningWaitingAskingOrUnreadThreadNeverDropsIntoTheShelf() {
        let layout = ThreadListPartition.build(input([
            thread("running", status: .working), thread("waiting", status: .waiting), thread("asks", status: .input), thread("news", unread: 1), thread("queued"),
        ], ["queued": ThreadListLifecycle(hasQueuedSend: true)]))
        XCTAssertEqual(shelf(layout), [])
        // A delegated task of another computer has no rank of its own, and still does not drop into the shelf while it runs.
        for isWorkingShelfOn in [true, false] {
            var remote = input([thread("remote", status: .working).copying()], ["remote": ThreadListLifecycle(isWorking: true)])
            remote.preferences.workingShelfEnabled = isWorkingShelfOn
            XCTAssertEqual(ThreadListPartition.build(remote).settledCount, 0)
        }
    }

    func testAReadThreadStaysInPriorityUntilItsHoldEnds() {
        var held = input([thread("read")])
        held.priorityHolds = ["read": false]
        XCTAssertEqual(ThreadListPartition.build(held).priorityThreadIDs, ["read"])
        held.priorityHolds = [:]
        XCTAssertEqual(shelf(ThreadListPartition.build(held)), ["read"])
    }

    func testAMachineThatCannotSettleKeepsItsList() {
        let layout = ThreadListPartition.build(input((0..<12).map { thread("t\($0)") }, canSettle: false))
        XCTAssertEqual(layout.settledCount, 0)
        XCTAssertEqual(layout.hiddenIdleCount, 2)
    }

    func testAShelfRowOffersReopenAndTheOpenThreadStaysInTheClosedShelf() throws {
        var closed = input([thread("a"), thread("b")], open: false)
        closed.selectedThreadID = "b"
        let layout = ThreadListPartition.build(closed)
        XCTAssertEqual(shelf(layout), ["b"])
        let row = try XCTUnwrap(layout.items.compactMap { if case .row(let row) = $0 { row } else { nil } }.first)
        XCTAssertTrue(ThreadRowActionContext(row: row, capabilities: [.settlement], calls: [.unsettle]).canUnsettle)
    }

    func testReopenIsReadFromTheCardAndKeepsTheStoredStateApart() {
        func record(_ override: String?) -> LiveThreadCardLifecycleRecord {
            LiveThreadListCatalogStore.parseLifecycleRecord(
                from: override.map { ["settledOverride": $0] } ?? [:], transportEnvironmentID: "e", rawThreadID: "t", status: .ready, branch: nil,
                providerInstanceID: nil, updatedAtMs: 0
            )
        }
        XCTAssertEqual([record(nil), record("active"), record("settled")].map(\.isKeptActive), [false, true, false])
        XCTAssertEqual([record(nil), record("active"), record("settled")].map(\.settled), [false, false, true])
    }

    func testACoordinatorHasItsLineAboveTheShelfAndInIt() {
        for isKept in [true, false] {
            var boss = thread("boss")
            boss = boss.copying(childCounts: { var counts = boss.childCounts; counts.group = LaunchedGroupCounts(total: 1809, unread: 0); return counts }())
            var lifecycle = ThreadListLifecycle()
            lifecycle.isKeptActive = isKept
            let layout = ThreadListPartition.build(input([boss], ["boss": lifecycle]))
            XCTAssertEqual(layout.settledCount, isKept ? 0 : 1)
            XCTAssertEqual(layout.items.compactMap { if case .launchGroup(let group) = $0 { group.counts.total } else { nil } }, [1809])
        }
    }

    func testTheShelfFollowsTheChosenSort() {
        var sorted = input([thread("old", created: 1, updated: 9), thread("new", created: 5, updated: 6)])
        XCTAssertEqual(shelf(ThreadListPartition.build(sorted)), ["old", "new"])
        sorted.preferences.sort = .created
        XCTAssertEqual(shelf(ThreadListPartition.build(sorted)), ["new", "old"])
    }

    func testTheLastRowNamesTheNextStepAndWhatIsLeft() {
        func paging(_ hidden: Int, isAtLeast: Bool = false) -> ThreadListPaging {
            var paging = ThreadListPaging(hidden: hidden, loading: false, failed: false, canShowLess: false, offersMore: true)
            (paging.step, paging.isAtLeast) = (20, isAtLeast)
            return paging
        }
        XCTAssertEqual(paging(574).label, "Show 20 more")
        XCTAssertEqual(paging(574).remainingLabel, "574 left")
        XCTAssertEqual(paging(574, isAtLeast: true).remainingLabel, "574+ left")
        XCTAssertEqual(paging(7).label, "Show 7 more")
        XCTAssertNil(paging(20).remainingLabel)
        XCTAssertEqual(ThreadListShelf.settled.countLabel(12, locale: Locale(identifier: "fr")), "12 conversations", "the word of the Threads tab")
        XCTAssertEqual(ThreadListShelf.settled.countLabel(12, isAtLeast: true, locale: Locale(identifier: "ko")), "스레드 12+개")
        XCTAssertEqual(GoatL10n.sourceTextInContext("thread-list", "\("574+") left", locale: Locale(identifier: "ko")), "574+개 남음")
    }
}
