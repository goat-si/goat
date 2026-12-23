import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Stopping background work (RN `ThreadDetailScreen.tsx:641-756`, `threadExecution.ts:773-790`). What the status line shows is in
/// `Build27StatusLineTests`.
@MainActor
final class ThreadBackgroundWorkMountTests: XCTestCase {
    private func work(canOperate: Bool = true, items: [ThreadBackgroundWork.Item]? = nil) -> ThreadBackgroundWork {
        ThreadBackgroundWork(items: items ?? [
            .init(taskID: "cmd", kind: .command, label: "pnpm test", description: "pnpm test", childThreadID: nil, waiting: false),
        ], parentBusy: false, canOperateThread: canOperate)
    }

    func testAStopStaysPendingWhileItsTasksRemainForTenSeconds() {
        let now = Date(timeIntervalSince1970: 100)
        XCTAssertTrue(ThreadBackgroundStopRequest(taskIDs: ["cmd"], retryAt: nil).isPending(running: ["cmd"], now: now))
        let sent = ThreadBackgroundStopRequest(taskIDs: ["cmd"], retryAt: now.addingTimeInterval(10))
        XCTAssertTrue(sent.isPending(running: ["cmd"], now: now))
        XCTAssertFalse(sent.isPending(running: [], now: now), "the work it named is gone")
        XCTAssertFalse(sent.isPending(running: ["cmd"], now: now.addingTimeInterval(10)), "the retry window ended")
    }

    private let scaffold = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    func testStoppingCallsTheThreadAndReportsAFailure() async {
        let store = ThreadBackgroundStopStore()
        let model = ThreadFloatingControlModel(stopStore: store)
        model.backgroundWork = work()
        let stop = Task { await model.stopTasks(thread: scaffold, client: PreviewGoatCoreClient()) }
        // discipline-allow: test-fixed-sleep polls for the sent stop with a deadline; it never reads a result after a fixed wait
        for _ in 0..<250 where store.request(for: scaffold)?.retryAt == nil { try? await Task.sleep(for: .milliseconds(20)) }
        XCTAssertNotNil(store.request(for: scaffold)?.retryAt, "a sent stop waits for the work to clear")
        XCTAssertTrue(model.isStopping(thread: scaffold))
        XCTAssertNil(model.backgroundStopFailure)

        // RN keeps the request above the screen: a remounted screen sees it and sends no second stop.
        let remounted = ThreadFloatingControlModel(stopStore: store)
        remounted.backgroundWork = work()
        XCTAssertTrue(remounted.isStopping(thread: scaffold))
        stop.cancel()

        let failing = PreviewGoatCoreClient()
        failing.forcedError = .rpcFailure(message: "host refused")
        let other = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        other.backgroundWork = work()
        await other.stopTasks(thread: scaffold, client: failing)
        XCTAssertNotNil(other.backgroundStopFailure)
        XCTAssertFalse(other.isStopping(thread: scaffold), "a failed stop gives Stop back")
    }

    func testTheStopNamesTheMachineThatReportedTheWork() async {
        let model = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        model.backgroundWork = work()
        let elsewhere = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ios-scaffold")
        await model.stopTasks(thread: elsewhere, client: PreviewGoatCoreClient())
        XCTAssertNotNil(model.backgroundStopFailure, "the same id on another machine is not stopped")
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
        await model.stopTasks(thread: scaffold, client: PreviewGoatCoreClient())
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
