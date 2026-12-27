import XCTest
@testable import GoatMobileiOSCore

/// RN `buildThreadListV2Items` / `buildThreadListV2ListItems` behaviour on native data.
final class ThreadsListPartitionTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func layout(
        _ threads: [ThreadSummary],
        _ lifecycle: ThreadListLifecycleSnapshot,
        configure: (inout ThreadListPartitionInput) -> Void = { _ in }
    ) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.now = F.now
        configure(&input)
        return ThreadListPartition.build(input)
    }

    private func ids(_ layout: ThreadListLayout) -> [String] { layout.items.map(\.id) }

    func testShelvesFollowRNPrecedenceAndOrder() {
        let threads = [
            F.thread("settled"), F.thread("approval", runState: .needsApproval), F.thread("active"),
            F.thread("snoozedLate"), F.thread("pinned", pinned: true), F.thread("running", runState: .running),
            F.thread("snoozedSoon"), F.thread("unread", unread: 2), F.thread("working"),
        ]
        let lifecycle = F.snapshot([
            "settled": ThreadListLifecycle(settled: true),
            "snoozedLate": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(7200)),
            "snoozedSoon": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(600)),
            "working": ThreadListLifecycle(isWorking: true),
            "active": F.kept,
        ])
        let result = layout(threads, lifecycle) { input in
            input.preferences = ThreadListShelfPreferences(
                workingShelfExpanded: true, snoozedShelfExpanded: true, settledShelfExpanded: true)
        }
        XCTAssertEqual(ids(result), [
            "pinned-header", "row:pinned",
            "priority-header", "row:approval", "row:running", "row:unread",
            "row:active",
            "shelf:Working", "row:working",
            "shelf:Settled", "row:settled",
            "shelf:Snoozed", "row:snoozedSoon", "row:snoozedLate",
        ])
        XCTAssertEqual(result.priorityThreadIDs, ["approval", "running", "unread"])
        let slim = result.rows.filter { $0.variant == .slim }.map(\.id)
        XCTAssertEqual(slim, ["settled", "snoozedSoon", "snoozedLate"])
    }

    func testThreadsDividerOnlyWhenPriorityHasRows() {
        let lifecycle = F.snapshot(["a": F.kept, "b": F.kept])
        XCTAssertEqual(ids(layout([F.thread("a"), F.thread("b")], lifecycle)), ["row:a", "row:b"])
        XCTAssertEqual(ids(layout([F.thread("hot", runState: .running), F.thread("a")], lifecycle)), ["priority-header", "row:hot", "threads-divider", "row:a"])
        XCTAssertEqual(ids(layout([F.thread("hot", runState: .running)], lifecycle)), ["priority-header", "row:hot"])
    }

    func testCollapsedShelvesShowCountsAndOnlyTheSelectedRow() {
        let threads = [F.thread("s1"), F.thread("s2"), F.thread("z1")]
        let lifecycle = F.snapshot([
            "s1": ThreadListLifecycle(settled: true), "s2": ThreadListLifecycle(settled: true),
            "z1": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(60)),
        ])
        let collapsed = layout(threads, lifecycle) { $0.selectedThreadID = "s2" }
        XCTAssertEqual(ids(collapsed), ["shelf:Settled", "row:s2", "shelf:Snoozed"])
        XCTAssertTrue(collapsed.items.contains(.shelfHeader(.settled, count: 2, expanded: false)))
        XCTAssertTrue(collapsed.items.contains(.shelfHeader(.snoozed, count: 1, expanded: false)))
    }

    func testHostWithoutSettlementOrSnoozeListsEverythingAsActive() {
        let threads = [F.thread("a"), F.thread("b")]
        let lifecycle = F.snapshot([
            "a": ThreadListLifecycle(settled: true),
            "b": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(600)),
        ], capabilities: .baseline)
        XCTAssertEqual(ids(layout(threads, lifecycle)), ["row:a", "row:b"])
    }

    func testExpiredSnoozeReturnsToTheList() {
        var kept = F.kept
        kept.snoozedUntil = F.now.addingTimeInterval(-1)
        XCTAssertEqual(ids(layout([F.thread("a")], F.snapshot(["a": kept]))), ["row:a"])
    }

    func testWorkingShelfTurnedOffKeepsWorkingRowsActive() {
        let lifecycle = F.snapshot(["w": ThreadListLifecycle(isWorking: true)])
        let off = layout([F.thread("w")], lifecycle) { $0.preferences.workingShelfEnabled = false }
        XCTAssertEqual(ids(off), ["row:w"])
        let on = layout([F.thread("w")], lifecycle)
        XCTAssertEqual(ids(on), ["shelf:Working"])
    }

    func testPriorityHoldKeepsAReadRowUntilItsSettledStateChanges() {
        let lifecycle = F.snapshot([:])
        let held = layout([F.thread("read")], lifecycle) { $0.priorityHolds = ["read": false] }
        XCTAssertEqual(ids(held), ["priority-header", "row:read"])
        let settledSince = layout([F.thread("read")], F.snapshot(["read": ThreadListLifecycle(settled: true)])) {
            $0.priorityHolds = ["read": false]
        }
        XCTAssertEqual(ids(settledSince), ["shelf:Settled"])
    }

    func testMachineAndProjectScopesKeepRunningWorkFromOtherProjects() {
        let threads = [
            F.thread("mine", project: "goat"), F.thread("other", project: "web"),
            F.thread("otherRunning", project: "web", runState: .running), F.thread("mbp", machine: "mbp"),
        ]
        let scoped = layout(threads, F.snapshot(["mine": F.kept, "other": F.kept, "mbp": F.kept])) {
            $0.machineID = "mac-studio"
            $0.projectName = "goat"
        }
        XCTAssertEqual(ids(scoped), ["priority-header", "row:otherRunning", "threads-divider", "row:mine"])
        XCTAssertTrue(scoped.hasAnyThreads)
    }

    func testSearchListsTheHostPageFlatWithShelfLooks() {
        let threads = [F.thread("a"), F.thread("b", unread: 1), F.thread("c")]
        let lifecycle = F.snapshot(["a": ThreadListLifecycle(settled: true)])
        let result = layout(threads, lifecycle) {
            $0.searchQuery = "Thread"
        }
        XCTAssertEqual(ids(result), ["row:a", "row:b", "row:c"])
        XCTAssertEqual(result.rows.first?.variant, .slim)
        let serverOnly = layout([F.thread("c")], lifecycle) {
            $0.searchQuery = "message body"
        }
        XCTAssertEqual(ids(serverOnly), ["row:c"], "a host match the scoring rejects still lists")
    }

    func testArchivedThreadsNeverListAndDoNotCountAsThreads() {
        let result = layout([F.thread("gone", archived: true)], F.snapshot([:]))
        XCTAssertTrue(result.items.isEmpty)
        XCTAssertFalse(result.hasAnyThreads)
    }

    func testSearchRanksATypoMatchBeforeAPreviewOnlyHostMatch() {
        let keychain = ThreadSummary(id: "k", title: "Refactor keychain cutover", projectName: "goat", machineName: "m",
                                     previewText: "", runState: .idle, unreadCount: 0,
                                     isPinned: false, machineID: "m")
        let other = ThreadSummary(id: "o", title: "Polish dock", projectName: "goat", machineName: "m",
                                  previewText: "mentions keychain", runState: .idle,
                                  unreadCount: 0, isPinned: false, machineID: "m")
        let typo = layout([other, keychain], F.snapshot([:])) { $0.searchQuery = "keychian" }
        XCTAssertEqual(ids(typo), ["row:k", "row:o"],
                       "RN palette search tolerates one transposition; a host match on the preview lists after it")
    }
}
