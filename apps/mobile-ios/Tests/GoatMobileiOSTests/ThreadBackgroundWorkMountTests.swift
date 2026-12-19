import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The background status, its Stop and its composer card (RN `ThreadDetailScreen.tsx:641-756,885-912`,
/// `floating-working-control.tsx:96-99,494-517`, `ComposerStatusBanners.tsx:225-287`, `threadExecution.ts:773-790`).
@MainActor
final class ThreadBackgroundWorkMountTests: XCTestCase {
    private func work(canOperate: Bool = true, items: [ThreadBackgroundWork.Item]? = nil) -> ThreadBackgroundWork {
        ThreadBackgroundWork(items: items ?? [
            .init(taskID: "cmd", kind: .command, label: "pnpm test", description: "pnpm test", childThreadID: nil, waiting: false),
        ], parentBusy: false, canOperateThread: canOperate)
    }

    private func status(_ work: ThreadBackgroundWork?, width: Double = 390, pending: Bool = false, draft: Bool = false,
                        canOpen: Bool = true, stopping: Bool = false) -> FloatingWorkingStatus? {
        ThreadFloatingControlLogic.backgroundStatus(work: work, isDraft: draft, isReady: true, hasPendingRequest: pending,
                                                    stopping: stopping, availableWidth: width, control: FloatingControlState(),
                                                    canOpenSheet: canOpen)
    }

    func testAStopStaysPendingWhileItsTasksRemainForTenSeconds() {
        let now = Date(timeIntervalSince1970: 100)
        let items = work().items
        XCTAssertTrue(ThreadBackgroundStopRequest(taskIDs: ["cmd"], retryAt: nil).isPending(tasks: items, now: now))
        let sent = ThreadBackgroundStopRequest(taskIDs: ["cmd"], retryAt: now.addingTimeInterval(10))
        XCTAssertTrue(sent.isPending(tasks: items, now: now))
        XCTAssertFalse(sent.isPending(tasks: [], now: now), "the work it named is gone")
        XCTAssertFalse(sent.isPending(tasks: items, now: now.addingTimeInterval(10)), "the retry window ended")
    }

    func testTheStatusShowsInTheCapsuleWithItsStopWhenItFits() throws {
        let capsule = try XCTUnwrap(status(work()))
        XCTAssertEqual(capsule.kind, .background)
        XCTAssertEqual(capsule.placement, .capsule)
        XCTAssertEqual(capsule.label, "Running · pnpm test")
        let control = ThreadFloatingControlLogic.withBackgroundStop(FloatingControlState(), status: capsule)
        XCTAssertEqual(control.stop, FloatingStopAction(label: "Stop", accessibilityLabel: "Stop background work", disabled: false))
        XCTAssertEqual(control.visibleSegments, [.stop(try XCTUnwrap(control.stop))], "Stop is the capsule's trailing action")
    }

    func testANarrowComposerMovesTheWorkToTheCardWithoutACapsuleStop() throws {
        let card = try XCTUnwrap(status(work(), width: 150))
        XCTAssertEqual(card.placement, .composerCard)
        XCTAssertEqual(card.cardBackgroundItems.map(\.label), ["pnpm test"])
        XCTAssertNil(ThreadFloatingControlLogic.withBackgroundStop(FloatingControlState(), status: card).stop)
    }

    func testStopIsDisabledWithoutPermissionAndReadsStoppingWhilePending() throws {
        let denied = try XCTUnwrap(status(work(canOperate: false)))
        XCTAssertEqual(ThreadFloatingControlLogic.withBackgroundStop(FloatingControlState(), status: denied).stop?.disabled, true)
        let stopping = try XCTUnwrap(status(work(), stopping: true))
        XCTAssertEqual(ThreadFloatingControlLogic.withBackgroundStop(FloatingControlState(), status: stopping).stop?.label, "Stopping...")
    }

    func testNoStatusWithoutItsSheetOnADraftOrUnderAPendingRequest() {
        XCTAssertNil(status(work(), canOpen: false), "no status points at a sheet that cannot open")
        XCTAssertNil(status(work(), pending: true), "an approval or question takes the slot")
        XCTAssertNil(status(work(), draft: true))
        XCTAssertNil(status(nil))
        XCTAssertNil(status(work(items: [])))
    }

    private let scaffold = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    func testStoppingCallsTheThreadAndReportsAFailure() async {
        let store = ThreadBackgroundStopStore()
        let model = ThreadFloatingControlModel(stopStore: store)
        model.backgroundWork = work()
        let stop = Task { await model.stopBackgroundWork(thread: scaffold, client: PreviewGoatCoreClient()) }
        // discipline-allow: test-fixed-sleep polls for the sent stop with a deadline; it never reads a result after a fixed wait
        for _ in 0..<250 where store.request(for: scaffold)?.retryAt == nil { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertNotNil(store.request(for: scaffold)?.retryAt, "a sent stop waits for the work to clear")
        XCTAssertTrue(model.isBackgroundStopPending(thread: scaffold))
        XCTAssertNil(model.backgroundStopFailure)

        // RN keeps the request above the screen: a remounted screen sees it and sends no second stop.
        let remounted = ThreadFloatingControlModel(stopStore: store)
        remounted.backgroundWork = work()
        XCTAssertTrue(remounted.isBackgroundStopPending(thread: scaffold))
        stop.cancel()

        let failing = PreviewGoatCoreClient()
        failing.forcedError = .rpcFailure(message: "host refused")
        let other = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        other.backgroundWork = work()
        await other.stopBackgroundWork(thread: scaffold, client: failing)
        XCTAssertNotNil(other.backgroundStopFailure)
        XCTAssertFalse(other.isBackgroundStopPending(thread: scaffold), "a failed stop gives Stop back")
    }

    func testTheStopNamesTheMachineThatReportedTheWork() async {
        let model = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        model.backgroundWork = work()
        let elsewhere = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ios-scaffold")
        await model.stopBackgroundWork(thread: elsewhere, client: PreviewGoatCoreClient())
        XCTAssertNotNil(model.backgroundStopFailure, "the same id on another machine is not stopped")
    }

    func testAHostThatStopsChildrenWithTheParentGetsOneStop() async {
        let child = ThreadBackgroundWork.Item(taskID: "a", kind: .subagent, label: "Inspect", description: "Inspect",
                                              childThreadID: "child-1", waiting: false)
        let stopped = StopRecorder()
        let delegated = ThreadBackgroundWork(items: [child], parentBusy: false, canOperateThread: true, delegatesChildStopToParent: true)
        _ = await stopThreadBackgroundWork(parent: "parent", work: delegated) { id in await stopped.add(id); return .init(failed: false) }
        let delegatedIDs = await stopped.ids
        XCTAssertEqual(delegatedIDs, ["parent"])
        let separate = StopRecorder()
        let each = ThreadBackgroundWork(items: [child], parentBusy: false, canOperateThread: true)
        _ = await stopThreadBackgroundWork(parent: "parent", work: each) { id in await separate.add(id); return .init(failed: false) }
        let separateIDs = await separate.ids
        XCTAssertEqual(Set(separateIDs), ["child-1", "parent"])
    }

    func testALoadedThreadIsReadyForBackgroundWorkWhateverItsMessages() async throws {
        let detail = try await PreviewGoatCoreClient().loadThreadDetail(threadID: "thr-keychain", machineID: nil)
        XCTAssertTrue(ThreadFloatingControlLogic.isBackgroundReady(.loaded(detail)), "RN gates on a ready thread, not its messages")
        XCTAssertFalse(ThreadFloatingControlLogic.isBackgroundReady(.loading))
    }

    func testWithoutPermissionNothingIsStopped() async {
        let store = ThreadBackgroundStopStore()
        let model = ThreadFloatingControlModel(stopStore: store)
        model.backgroundWork = work(canOperate: false)
        await model.stopBackgroundWork(thread: scaffold, client: PreviewGoatCoreClient())
        XCTAssertNil(store.request(for: scaffold))
    }

    func testTheSheetRouteGatesTheEntry() {
        let registry = GoatDestinationRegistry()
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
        let ref = GoatThreadRef(environmentId: "mac-1", threadId: "t1")
        XCTAssertNil(ThreadChromeDestinations.routed(through: nav, thread: ref).floating.openBackgroundWork)
        registry.register(.threadBackgroundWork) { _ in Text("Background work") }
        XCTAssertNotNil(ThreadChromeDestinations.routed(through: nav, thread: ref).floating.openBackgroundWork)
    }
}

private actor StopRecorder {
    var ids: [String] = []
    func add(_ id: String) { ids.append(id) }
}
