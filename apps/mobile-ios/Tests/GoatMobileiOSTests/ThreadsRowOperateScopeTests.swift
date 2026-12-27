import XCTest
@testable import GoatMobileiOSCore

/// RN `canOperateThread` / `triageOnly` gating (`thread-list-v2-items.tsx:118,603-606,965-967,1434-1479`)
/// and the project-filter exception for active work (`threadListV2.ts:488-495`).
final class ThreadsRowOperateScopeTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func ctx(_ life: ThreadListLifecycle, variant: ThreadListRowVariant = .card) -> ThreadRowActionContext {
        let row = ThreadListRowModel(thread: F.thread("a"), lifecycle: life, variant: variant, snoozed: false,
                                     pinned: false, canMoveUp: false, canMoveDown: false)
        return ThreadRowActionContext(row: row, capabilities: F.fullCapabilities, calls: Set(ThreadListCall.allCases),
                                      presets: [], workingShelfEnabled: true)
    }

    func testDeniedOperateScopeShowsNoSwipeAndNoMenu() {
        let denied = ctx(ThreadListLifecycle(canOperate: false))
        XCTAssertTrue(ThreadRowActionResolver.swipe(denied).isEmpty)
        XCTAssertEqual(ThreadRowActionResolver.menu(denied), [])
    }

    func testPendingOperateScopeOffersOnlyTriageActions() {
        let pending = ctx(ThreadListLifecycle(canOperate: false, operateScopePending: true))
        XCTAssertEqual(ThreadRowActionResolver.swipe(pending).primary?.action, .settle)
        XCTAssertEqual(ThreadRowActionResolver.menu(pending).map(\.title), ["Settle", "Snooze"])
    }

    func testPendingOperateScopeOnALegacyHostCannotArchive() {
        var context = ctx(ThreadListLifecycle(canOperate: false, operateScopePending: true))
        context.capabilities = .baseline
        XCTAssertTrue(ThreadRowActionResolver.swipe(context).isEmpty)
        XCTAssertEqual(ThreadRowActionResolver.menu(context), [])
    }

    func testProjectFilterKeepsInputAndQueuedWorkFromOtherProjects() {
        let threads = [F.thread("mine"), F.thread("input", project: "web"), F.thread("queued", project: "web"),
                       F.thread("idle", project: "web")]
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = F.snapshot(["input": ThreadListLifecycle(needsInput: true),
                                      "queued": ThreadListLifecycle(hasQueuedSend: true), "mine": F.kept, "idle": F.kept])
        input.projectName = "goat"
        input.now = F.now
        XCTAssertEqual(ThreadListPartition.build(input).items.map(\.id),
                       ["priority-header", "row:input", "threads-divider", "row:mine", "row:queued"])
    }
}
