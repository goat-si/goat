import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 14 rows on the Threads tab's read actions (RN `thread-list-v2-items.tsx:562-582`,
/// `thread-list-v2-priority-header.tsx:49-73`, `threadListPriority.ts:256-310`).
@MainActor
final class ThreadsPassFourteenTests: XCTestCase {
    private typealias F = ThreadListFixtures
    private let destinations = ThreadsTabDestinations(openMachines: {}, addConnection: {})

    private func visits(_ client: PreviewGoatCoreClient) -> [(threadID: String, visitedAt: Date?)] {
        let state = PreviewThreadListState.state(for: client)
        return state.lock.withLock { state.visits }
    }

    private func row(_ id: String, _ life: ThreadListLifecycle) -> ThreadListRowModel {
        ThreadListRowModel(thread: F.thread(id), lifecycle: life, variant: .card, snoozed: false, pinned: false,
                           canMoveUp: false, canMoveDown: false)
    }

    /// RN `handleAcknowledgeWoke` visits at the wake, so a completion after it stays unread (`:562-569`).
    func testDismissingWokeVisitsAtTheWake() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        var life = ThreadListLifecycle(isWoke: true)
        let wokeAt = Date(timeIntervalSince1970: 1_800_000_000)
        life.wokeAt = wokeAt
        await vm.perform(.dismissWoke, on: row("thr-ci-nightly", life), client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(visits(client).last?.threadID, "thr-ci-nightly")
        XCTAssertEqual(visits(client).last?.visitedAt, wokeAt)
    }

    /// P15C-01: RN's Woke tap does nothing without a wake time (`thread-list-v2-items.tsx:562-563`); visiting now
    /// would also read a later unseen completion.
    func testDismissingWokeWithoutAWakeTimeVisitsNothing() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await vm.perform(.dismissWoke, on: row("thr-ci-nightly", ThreadListLifecycle(isWoke: true)), client: client,
                         destinations: destinations, refresh: {})
        XCTAssertTrue(visits(client).isEmpty)
    }

    /// A new preview client never inherits another client's list state: the state belongs to the client, so a new
    /// client presented under a released client's key (what a reused address gives) gets a fresh, empty state.
    func testANewClientNeverInheritsAFreedClientsState() async throws {
        var freedKey: ObjectIdentifier?
        weak var freedState: PreviewThreadListState?
        var heldState: PreviewThreadListState?
        do {
            let freed = PreviewGoatCoreClient()
            freedKey = ObjectIdentifier(freed)
            try await freed.markThreadRead(threadID: "thr-ci-nightly", visitedAt: nil)
            heldState = PreviewThreadListState.state(for: freed)
            freedState = heldState
        }
        let key = try XCTUnwrap(freedKey)
        let newClient = PreviewGoatCoreClient()
        let state = PreviewThreadListState.state(forKey: key, client: newClient)
        XCTAssertFalse(state === heldState, "a state still alive stays with its own client")
        XCTAssertTrue(state.lock.withLock { state.visits.isEmpty })
        heldState = nil
        XCTAssertNil(freedState, "the released client's state goes with it")
        let again = PreviewThreadListState.state(forKey: key, client: PreviewGoatCoreClient())
        XCTAssertTrue(again.lock.withLock { again.visits.isEmpty })
    }

    /// RN `handleMarkRemoteRead` visits at the wake when it is still ahead of now, else now (`:570-581`).
    func testRemoteReadVisitsAtAWakeStillAhead() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        var ahead = ThreadListLifecycle(remoteMachineName: "mbp", isWoke: true)
        let future = F.now.addingTimeInterval(3_600)
        ahead.wokeAt = future
        await vm.perform(.markRead, on: row("thr-ci-nightly", ahead), client: client, destinations: destinations, refresh: {})
        XCTAssertEqual(visits(client).last?.visitedAt, future)
        var past = ahead
        past.wokeAt = F.now.addingTimeInterval(-3_600)
        await vm.perform(.markRead, on: row("thr-ci-nightly", past), client: client, destinations: destinations, refresh: {})
        XCTAssertNil(visits(client).last?.visitedAt, "a past wake visits now")
    }

    /// RN `markPriorityRead` restores a row whose visit fails (`threadListPriority.ts:294-310`).
    func testAFailedVisitRestoresTheRowsHold() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        vm.notePriorityRows(vm.layout(threads: threads, selectedThreadID: nil).settledByPriorityID)
        XCTAssertNotNil(vm.priorityHolds["thr-ci-nightly"])
        client.forcedError = .rpcFailure(message: "offline")
        await vm.clearReadThreads(threads: threads, client: client, refresh: {})
        XCTAssertNotNil(vm.priorityHolds["thr-ci-nightly"], "the failed visit keeps the row in Priority")
    }

    /// RN clears only the rows its Priority header shows (`thread-list-v2-priority-header.tsx:32-47`).
    func testClearReadReleasesOnlyThisLayoutsPriorityRows() async {
        let client = PreviewGoatCoreClient()
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        vm.notePriorityRows(["thr-elsewhere": false])
        XCTAssertFalse(vm.priorityClearPlan(threads: threads).releaseIDs.contains("thr-elsewhere"))
    }

    /// P15C-02: RN's header visits at the latest wake still ahead of now over every row it shows, not only the rows it
    /// marks (`thread-list-v2-priority-header.tsx:49-59`).
    func testPriorityReadVisitsAtTheLatestWakeOfAnyShownRow() async {
        let client = PreviewGoatCoreClient()
        let ahead = F.now.addingTimeInterval(7_200)
        let state = PreviewThreadListState.state(for: client)
        state.lock.withLock {
            var life = state.lifecycles["thr-pen-route"] ?? ThreadListLifecycle()
            life.wokeAt = ahead
            state.lifecycles["thr-pen-route"] = life
        }
        let vm = F.viewModel()
        await F.loadHostPage(vm, client)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: client)
        XCTAssertTrue(vm.layout(threads: threads, selectedThreadID: nil).priorityThreadIDs.contains("thr-pen-route"))
        XCTAssertFalse(vm.priorityMarkAllPlan(threads: threads).markReadIDs.contains("thr-pen-route"))
        await vm.markAllRead(threads: threads, client: client, refresh: {})
        XCTAssertFalse(visits(client).isEmpty)
        XCTAssertTrue(visits(client).allSatisfy { $0.visitedAt == ahead })
    }
}
