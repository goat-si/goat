import XCTest
@testable import GoatMobileiOSCore

/// Which swipe and long-press actions RN shows for each row state (`threadListV2.ts:126-149`,
/// `thread-list-v2-items.tsx:643-966,1373-1430`).
final class ThreadsRowActionsTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func row(_ thread: ThreadSummary, _ life: ThreadListLifecycle = ThreadListLifecycle(),
                     variant: ThreadListRowVariant = .card, snoozed: Bool = false, pinned: Bool = false,
                     canMoveUp: Bool = true, canMoveDown: Bool = true) -> ThreadListRowModel {
        ThreadListRowModel(thread: thread, lifecycle: life, variant: variant, snoozed: snoozed,
                           pinned: pinned, canMoveUp: canMoveUp, canMoveDown: canMoveDown)
    }

    private func ctx(_ row: ThreadListRowModel, caps: ThreadListCapabilities = F.fullCapabilities,
                     calls: Set<ThreadListCall> = Set(ThreadListCall.allCases),
                     working: Bool = true) -> ThreadRowActionContext {
        let presets = [ThreadListSnoozePreset(id: "tomorrow", label: "Tomorrow", whenLabel: "9:00",
                                              until: F.now.addingTimeInterval(86_400))]
        return ThreadRowActionContext(row: row, capabilities: caps, calls: calls, presets: presets,
                                      workingShelfEnabled: working, canOpenArrangement: true,
                                      canStartThreadOnBranch: true)
    }

    private func titles(_ entries: [ThreadRowMenuEntry]) -> [String] { entries.map(\.title) }

    func testActiveCardSwipesSettleWithSnoozeSecondary() {
        let swipe = ThreadRowActionResolver.swipe(ctx(row(F.thread("a"))))
        XCTAssertEqual(swipe.primary?.action, .settle)
        XCTAssertEqual(swipe.primary?.label, "Settle")
        XCTAssertEqual(swipe.snooze.map(titles), ["Tomorrow", "Custom…"])
    }

    func testSettledSlimRowSwipesUnsettleAndSnoozedRowSwipesWake() {
        let settled = ThreadRowActionResolver.swipe(ctx(row(F.thread("s"), ThreadListLifecycle(settled: true), variant: .slim)))
        XCTAssertEqual(settled.primary?.label, "Un-settle")
        let snoozed = ThreadRowActionResolver.swipe(ctx(row(F.thread("z"), variant: .slim, snoozed: true)))
        XCTAssertEqual(snoozed.primary?.label, "Wake")
        XCTAssertNil(snoozed.snooze)
    }

    func testHostWithoutSettlementSwipesArchiveAndCannotSnoozeWhenBusy() {
        let legacy = ThreadRowActionResolver.swipe(ctx(row(F.thread("a")), caps: .baseline))
        XCTAssertEqual(legacy.primary?.action, .archive)
        XCTAssertNil(legacy.snooze)
        let busy = ThreadRowActionResolver.swipe(ctx(row(F.thread("b"), ThreadListLifecycle(canSnooze: false))))
        XCTAssertNil(busy.snooze)
    }

    func testRemoteRowSwipesStopWhileRunningAndReadOnlyWhenUnread() {
        let remote = ThreadListLifecycle(remoteMachineName: "mbp")
        XCTAssertEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("r", runState: .running), remote))).primary?.action, .stop)
        XCTAssertEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("u", unread: 1), remote))).primary?.action, .markRead)
        XCTAssertTrue(ThreadRowActionResolver.swipe(ctx(row(F.thread("q"), remote))).isEmpty)
        XCTAssertTrue(ThreadRowActionResolver.swipe(ctx(row(F.thread("u2", unread: 1), remote), calls: [])).isEmpty)
    }

    /// RN `canMarkRemoteRead` is `isUnread || showsWoke`, and both hold only on a ready row
    /// (`thread-list-v2-items.tsx:481-486,601`).
    func testRemoteReadNeedsAReadyRow() {
        let remote = ThreadListLifecycle(remoteMachineName: "mbp")
        let failed = ThreadRowActionResolver.swipe(ctx(row(F.thread("f", runState: .failed, unread: 1), remote)))
        XCTAssertNotEqual(failed.primary?.action, .markRead)
        let waiting = ThreadListLifecycle(remoteMachineName: "mbp", isWaiting: true)
        XCTAssertNotEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("w", unread: 1), waiting))).primary?.action, .markRead)
        let wokeFailed = ThreadListLifecycle(remoteMachineName: "mbp", isWoke: true)
        // An unseen failure: a seen one reads as ready (P14B-09, `threadListPriority.ts:86-94`).
        XCTAssertNotEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("k", runState: .failed, unread: 1), wokeFailed)))
            .primary?.action, .markRead)
        let woke = ThreadListLifecycle(remoteMachineName: "mbp", isWoke: true)
        XCTAssertEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("o"), woke))).primary?.action, .markRead)
        XCTAssertFalse(titles(ThreadRowActionResolver.menu(ctx(row(F.thread("m", runState: .failed, unread: 1), remote))))
            .contains("Mark as read"))
    }

    func testSnoozableCardMenuOrder() {
        let menu = ThreadRowActionResolver.menu(ctx(row(F.thread("a"), ThreadListLifecycle(branch: "main")), working: false))
        XCTAssertEqual(titles(menu), [
            "Copy thread", "New thread on branch", "Copy thread ID", "Settle", "Snooze", "Arrange threads…",
            "Move up", "Move down", "Pin", "Rename", "Regenerate title", "Auto-settle behavior", "Archive", "Delete",
        ])
        XCTAssertEqual(menu.first { $0.title == "Snooze" }.map { titles($0.children) }, ["Tomorrow", "Custom…"])
        XCTAssertTrue(menu.last?.destructive == true)
    }

    func testWorkingShelfTurnsOffActiveReorderButPinnedRowsStillReorder() {
        let active = ThreadRowActionResolver.menu(ctx(row(F.thread("a"))))
        XCTAssertFalse(titles(active).contains("Move up"))
        let pinned = ThreadRowActionResolver.menu(ctx(row(F.thread("p", pinned: true), pinned: true, canMoveUp: false)))
        XCTAssertTrue(titles(pinned).contains("Unpin"))
        XCTAssertEqual(pinned.first { $0.title == "Move up" }?.disabled, true)
    }

    func testSlimSnoozedAndLegacyMenus() {
        let slim = ThreadRowActionResolver.menu(ctx(row(F.thread("s", pinned: true), ThreadListLifecycle(settled: true), variant: .slim, pinned: true)))
        XCTAssertEqual(titles(slim), ["Copy thread", "Copy thread ID", "Un-settle", "Arrange threads…", "Unpin",
                                      "Rename", "Regenerate title", "Auto-settle behavior", "Archive", "Delete"])
        let snoozed = ThreadRowActionResolver.menu(ctx(row(F.thread("z"), variant: .slim, snoozed: true)))
        XCTAssertEqual(titles(snoozed), ["Copy thread", "Copy thread ID", "Wake thread", "Rename", "Regenerate title",
                                         "Auto-settle behavior", "Archive", "Delete"])
        let legacy = ThreadRowActionResolver.menu(ctx(row(F.thread("l")), caps: [.pinning]))
        XCTAssertEqual(titles(legacy), ["Copy thread", "Copy thread ID", "Archive", "Pin", "Rename", "Delete"])
    }

    func testClientWithoutTheExtensionKeepsOnlyCallsThatExist() {
        let menu = ThreadRowActionResolver.menu(ctx(row(F.thread("a")), caps: .baseline, calls: []))
        XCTAssertEqual(titles(menu), ["Copy thread", "Copy thread ID", "Archive", "Pin"])
        XCTAssertEqual(ThreadRowActionResolver.swipe(ctx(row(F.thread("a")), caps: .baseline, calls: [])).primary?.action, .archive)
    }

    func testTitleItemsFollowLifecycleAndTurnIntoProjectDisablesWhileRunning() {
        let life = ThreadListLifecycle(canMarkUnread: true, canTurnIntoProject: true, turnIntoProjectBlocked: true)
        let menu = ThreadRowActionResolver.menu(ctx(row(F.thread("a"), life)))
        XCTAssertTrue(titles(menu).contains("Mark unread"))
        XCTAssertEqual(menu.first { $0.title == "Turn into project" }?.disabled, true)
        let autoSettle = menu.first { $0.title == "Auto-settle behavior" }
        XCTAssertEqual(autoSettle?.children.map(\.checked), [true, false])
    }

    func testRemoteMenuForwardsOnlyWithTheHostCapability() {
        let remote = ThreadListLifecycle(remoteMachineName: "mbp")
        let plain = ThreadRowActionResolver.menu(ctx(row(F.thread("r", runState: .running, unread: 1), remote)))
        // A running row is not unread in RN (`isUnread` needs status ready, `thread-list-v2-items.tsx:481-482`).
        XCTAssertEqual(titles(plain), ["Copy thread", "Stop", "Copy thread ID"])
        let forwarded = ThreadRowActionResolver.menu(ctx(row(F.thread("r", unread: 1), remote),
                                                         caps: F.fullCapabilities.union(.remoteThreadCommands)))
        XCTAssertEqual(titles(forwarded), ["Copy thread", "Mark as read", "Pin", "Settle", "Snooze", "Rename",
                                           "Regenerate title", "Auto-settle behavior", "Copy thread ID"])
    }
}
