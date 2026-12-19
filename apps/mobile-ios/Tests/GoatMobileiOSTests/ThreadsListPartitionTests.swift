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
        ])
        let result = layout(threads, lifecycle) { input in
            input.preferences = ThreadListShelfPreferences(
                workingShelfExpanded: true, snoozedShelfExpanded: true, settledShelfExpanded: true)
        }
        XCTAssertEqual(ids(result), [
            "priority-header", "row:approval", "row:running", "row:unread",
            "threads-divider", "row:pinned", "row:active",
            "shelf:Working", "row:working",
            "shelf:Snoozed", "row:snoozedSoon", "row:snoozedLate",
            "shelf:Settled", "row:settled",
        ])
        XCTAssertEqual(result.priorityThreadIDs, ["approval", "running", "unread"])
        let slim = result.rows.filter { $0.variant == .slim }.map(\.id)
        XCTAssertEqual(slim, ["snoozedSoon", "snoozedLate", "settled"])
    }

    func testThreadsDividerOnlyWhenPriorityHasRows() {
        let lifecycle = F.snapshot([:])
        XCTAssertEqual(ids(layout([F.thread("a"), F.thread("b")], lifecycle)), ["row:a", "row:b"])
        XCTAssertEqual(ids(layout([F.thread("hot", runState: .running)], lifecycle)), ["priority-header", "row:hot"])
    }

    func testCollapsedShelvesShowCountsAndOnlyTheSelectedRow() {
        let threads = [F.thread("s1"), F.thread("s2"), F.thread("z1")]
        let lifecycle = F.snapshot([
            "s1": ThreadListLifecycle(settled: true), "s2": ThreadListLifecycle(settled: true),
            "z1": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(60)),
        ])
        let collapsed = layout(threads, lifecycle) { $0.selectedThreadID = "s2" }
        XCTAssertEqual(ids(collapsed), ["shelf:Snoozed", "shelf:Settled", "row:s2"])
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
        let lifecycle = F.snapshot(["a": ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(-1))])
        XCTAssertEqual(ids(layout([F.thread("a")], lifecycle)), ["row:a"])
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

    func testSettledShelfPagesAndOffersShowMoreAndLess() {
        let threads = (0..<25).map { F.thread("s\($0)") }
        let lifecycle = F.snapshot(Dictionary(uniqueKeysWithValues: threads.map { ($0.id, ThreadListLifecycle(settled: true)) }))
        let first = layout(threads, lifecycle) { $0.preferences.settledShelfExpanded = true }
        XCTAssertEqual(first.rows.count, 20)
        XCTAssertEqual(first.items.last, .showMore(hidden: 5, canShowLess: false))
        let second = layout(threads, lifecycle) {
            $0.preferences.settledShelfExpanded = true
            $0.settledLimit = 40
        }
        XCTAssertEqual(second.rows.count, 25)
        XCTAssertEqual(second.items.last, .showMore(hidden: 0, canShowLess: true))
    }

    func testMachineAndProjectScopesKeepRunningWorkFromOtherProjects() {
        let threads = [
            F.thread("mine", project: "goat"), F.thread("other", project: "web"),
            F.thread("otherRunning", project: "web", runState: .running), F.thread("mbp", machine: "mbp"),
        ]
        let scoped = layout(threads, F.snapshot([:])) {
            $0.machineID = "mac-studio"
            $0.projectName = "goat"
        }
        XCTAssertEqual(ids(scoped), ["priority-header", "row:otherRunning", "threads-divider", "row:mine"])
        XCTAssertTrue(scoped.hasAnyThreads)
    }

    func testSearchListsMatchesFlatWithShelfLooksAndServerMatchesAfter() {
        let threads = [F.thread("a"), F.thread("b", unread: 1), F.thread("c")]
        let lifecycle = F.snapshot(["a": ThreadListLifecycle(settled: true)])
        let result = layout(threads, lifecycle) {
            $0.searchQuery = "Thread"
            $0.searchMatches = [F.thread("c"), F.thread("zz")]
        }
        XCTAssertEqual(ids(result), ["row:a", "row:b", "row:c", "row:zz"], "a server match not paged in yet still lists")
        XCTAssertEqual(result.rows.first?.variant, .slim)
        let serverOnly = layout(threads, lifecycle) {
            $0.searchQuery = "message body"
            $0.searchMatches = [F.thread("c")]
        }
        XCTAssertEqual(ids(serverOnly), ["row:c"])
    }

    func testArchivedThreadsNeverListAndDoNotCountAsThreads() {
        let result = layout([F.thread("gone", archived: true)], F.snapshot([:]))
        XCTAssertTrue(result.items.isEmpty)
        XCTAssertFalse(result.hasAnyThreads)
    }

    func testSearchRanksATypoMatchAndDropsSubstringOnlyPreviewHits() {
        let keychain = ThreadSummary(id: "k", title: "Refactor keychain cutover", projectName: "goat", machineName: "m",
                                     previewText: "", updatedRelativeLabel: "1m", runState: .idle, unreadCount: 0,
                                     isPinned: false, machineID: "m")
        let other = ThreadSummary(id: "o", title: "Polish dock", projectName: "goat", machineName: "m",
                                  previewText: "mentions keychain", updatedRelativeLabel: "1m", runState: .idle,
                                  unreadCount: 0, isPinned: false, machineID: "m")
        let typo = layout([other, keychain], F.snapshot([:])) { $0.searchQuery = "keychian" }
        XCTAssertEqual(ids(typo), ["row:k"], "RN palette search tolerates one transposition and ignores the preview")
    }
}
