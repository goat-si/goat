import XCTest
@testable import GoatMobileiOSCore

/// The row's Woke label and queued-message icon (RN `thread-list-v2-items.tsx:486,562-569,1095-1135,1347`) and
/// Priority's Clear read threads (`thread-list-v2-priority-header.tsx:41-47`, `threadListPriority.ts:256-291`).
@MainActor
final class ThreadsWokeQueuedTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func row(status: ThreadListStatus = .ready, unread: Int = 0, lifecycle: ThreadListLifecycle = ThreadListLifecycle(),
                     variant: ThreadListRowVariant = .card, snoozed: Bool = false) -> ThreadListRowModel {
        let thread = ThreadSummary(id: "t", title: "Markdown Diff Renderer Benchmarks", projectName: "goat",
                                   machineName: "mac-studio", previewText: "", runState: .idle, unreadCount: unread,
                                   isPinned: false, machineID: "mac-studio", status: status)
        return ThreadListRowModel(thread: thread, lifecycle: lifecycle, variant: variant, snoozed: snoozed, pinned: false,
                                  canMoveUp: false, canMoveDown: false)
    }

    func testAWokeReadyCardShowsWokeDismissibleOnlyWithTheReadCall() {
        let woke = row(lifecycle: ThreadListLifecycle(isWoke: true))
        XCTAssertEqual(ThreadRowTrailing.resolve(woke, snoozeWakeLabel: nil, canDismissWoke: true), .woke(dismissible: true))
        XCTAssertEqual(ThreadRowTrailing.resolve(woke, snoozeWakeLabel: nil, canDismissWoke: false), .woke(dismissible: false))
        let working = row(status: .working, lifecycle: ThreadListLifecycle(isWoke: true))
        XCTAssertEqual(ThreadRowTrailing.resolve(working, snoozeWakeLabel: nil, canDismissWoke: true),
                       .status(ThreadRowStatusPresentation.presentation(for: .working)!), "RN shows Woke only on a ready row")
        let slim = row(lifecycle: ThreadListLifecycle(isWoke: true), variant: .slim)
        XCTAssertEqual(ThreadRowTrailing.resolve(slim, snoozeWakeLabel: nil, canDismissWoke: true), .time,
                       "a slim row keeps its time")
    }

    func testAQueuedSendShowsTheQueuedIcon() {
        XCTAssertTrue(ThreadRowTrailing.showsQueuedIcon(row(lifecycle: ThreadListLifecycle(hasQueuedSend: true))))
        XCTAssertTrue(ThreadRowTrailing.showsQueuedIcon(row(lifecycle: ThreadListLifecycle(hasQueuedSend: true), variant: .slim)))
        XCTAssertFalse(ThreadRowTrailing.showsQueuedIcon(row()))
    }

    func testWokeDismissNeedsTheReadCallAndOperateScope() {
        let woke = row(lifecycle: ThreadListLifecycle(isWoke: true))
        func context(_ row: ThreadListRowModel, calls: Set<ThreadListCall>) -> ThreadRowActionContext {
            ThreadRowActionContext(row: row, capabilities: F.fullCapabilities, calls: calls, presets: [],
                                   workingShelfEnabled: true, canOpenArrangement: false, canStartThreadOnBranch: false)
        }
        XCTAssertTrue(context(woke, calls: [.markRead]).canDismissWoke)
        XCTAssertFalse(context(woke, calls: []).canDismissWoke)
        let blocked = row(lifecycle: ThreadListLifecycle(canOperate: false, isWoke: true))
        XCTAssertFalse(context(blocked, calls: [.markRead]).canDismissWoke)
        XCTAssertFalse(context(row(), calls: [.markRead]).canDismissWoke, "only a woke row")
    }

    /// RN enables Clear read threads for a Priority row with an unseen completion or a wake that this connection can
    /// mark read, and marks it read (`threadListPriority.ts:256-291`, `thread-list-v2-priority-header.tsx:44-47`).
    func testClearReadMarksAnUnreadPriorityRowRead() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        let plan = vm.priorityClearPlan(threads: threads)
        XCTAssertTrue(plan.markReadIDs.contains("thr-ci-nightly"), "the failed unread row is Priority rank 2")
        XCTAssertFalse(plan.markReadIDs.contains("thr-keychain"), "an approval stays")
        XCTAssertTrue(vm.canClearRead(threads: threads))
    }

    func testClearReadNeedsTheReadCall() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: UnconfiguredGoatCoreClient())
        XCTAssertTrue(vm.priorityClearPlan(threads: threads).markReadIDs.isEmpty)
    }

    /// The preview host's read call leaves nothing unseen and no wake, so the demo's Clear read and Woke dismiss take
    /// the row out of Priority as RN's visit does.
    func testThePreviewReadCallClearsUnreadAndWoke() async throws {
        let client = PreviewGoatCoreClient()
        try await client.markThreadRead(threadID: "thr-ci-nightly", visitedAt: nil)
        let page = try await client.searchThreads(query: ThreadSearchQuery(limit: 200))
        XCTAssertEqual(page.items.first { $0.id == "thr-ci-nightly" }?.unreadCount, 0)
        let life = try await client.loadThreadListLifecycle(threadIDs: ["thr-ci-nightly"])
        XCTAssertFalse(life.lifecycle(for: "thr-ci-nightly").isWoke)
    }

    /// P14B-07: RN's Mark all as read takes every operable Priority row with an unseen completion or a wake, whatever
    /// its rank, releases it and visits it (`threadListPriority.ts:228-248`, `thread-list-v2-priority-header.tsx:43,78-81`).
    /// It uses the same visit as a single row; there is no bulk call.
    func testMarkAllReadTakesEveryUnreadPriorityRow() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        let plan = vm.priorityMarkAllPlan(threads: threads)
        // Beta feedback 2026-12-26: the pinned, working, unread thr-ios-scaffold sits in Pinned above Priority, so
        // Priority's Mark all read only takes the rows shown under Priority.
        XCTAssertEqual(Set(plan.markReadIDs), ["thr-keychain", "thr-ci-nightly"])
        XCTAssertFalse(plan.markReadIDs.contains("thr-ios-scaffold"), "a pinned row is not under Priority")
        XCTAssertEqual(Set(plan.releaseIDs), Set(plan.markReadIDs))
        XCTAssertFalse(plan.markReadIDs.contains("thr-pen-route"), "an input request with nothing unseen stays")
        XCTAssertTrue(vm.canMarkAllRead(threads: threads))
        await vm.loadLifecycle(threads: threads, client: UnconfiguredGoatCoreClient())
        XCTAssertFalse(vm.canMarkAllRead(threads: threads), "no read call, nothing to mark")
    }
}
