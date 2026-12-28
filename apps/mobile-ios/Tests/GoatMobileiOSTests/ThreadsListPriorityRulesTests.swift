import XCTest
@testable import GoatMobileiOSCore

/// RN Priority ranks, queued sends and raised hands (`threadListPriority.ts:164-205`,
/// `threadListV2LaunchFold.ts:99-107`, `threadSettled.ts:155-163`).
final class ThreadsListPriorityRulesTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func ids(_ threads: [ThreadSummary], _ lifecycles: [String: ThreadListLifecycle]) -> [String] {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = F.snapshot(lifecycles)
        input.now = F.now
        input.preferences = ThreadListShelfPreferences(snoozedShelfExpanded: true, settledShelfExpanded: true)
        return ThreadListPartition.build(input).items.map(\.id)
    }

    func testInputAndChildAttentionRankWithApprovalsAheadOfRunningWork() {
        let result = ids(
            [F.thread("running", runState: .running), F.thread("input"), F.thread("child"), F.thread("idle")],
            ["input": ThreadListLifecycle(needsInput: true), "child": ThreadListLifecycle(hasChildAttention: true), "idle": F.kept]
        )
        XCTAssertEqual(result, ["priority-header", "row:input", "row:child", "row:running", "threads-divider", "row:idle"])
    }

    func testWaitingRanksWithRunningAndWokeRanksWithUnread() {
        let result = ids(
            [F.thread("woke"), F.thread("waiting"), F.thread("unread", unread: 1)],
            ["woke": ThreadListLifecycle(isWoke: true), "waiting": ThreadListLifecycle(isWaiting: true)]
        )
        XCTAssertEqual(result, ["priority-header", "row:waiting", "row:woke", "row:unread"])
    }

    func testQueuedSendKeepsASettledThreadActive() {
        let result = ids([F.thread("q")], ["q": ThreadListLifecycle(settled: true, hasQueuedSend: true)])
        XCTAssertEqual(result, ["row:q"])
    }

    func testRaisedHandEndsASnoozeBeforeItsTime() {
        var raised = F.kept
        (raised.snoozedUntil, raised.raisedHandWhileSnoozed) = (F.now.addingTimeInterval(3600), true)
        XCTAssertEqual(ids([F.thread("z")], ["z": raised]), ["row:z"])
    }

    func testSnoozedApprovalStaysOnTheSnoozedShelfUntilTheHandIsRaised() {
        let snoozed = ThreadListLifecycle(snoozedUntil: F.now.addingTimeInterval(3600))
        XCTAssertEqual(ids([F.thread("z", runState: .needsApproval)], ["z": snoozed]), ["shelf:Snoozed", "row:z"])
    }
}
