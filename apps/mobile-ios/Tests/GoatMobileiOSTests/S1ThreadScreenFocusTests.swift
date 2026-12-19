import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// What the thread screen does when it gains and loses focus (iOS parity pass 14, P14B-01 and P14B-08):
/// RN's visit tracker (`ThreadDetailScreen.tsx:1227-1233`, `threadVisits.ts`), the Pen active scope
/// (`ThreadPenFocusScope.tsx`, `penActiveScope.ts`) and the return landing (`useThreadFeedReturnLanding.ts`).
@MainActor
final class S1ThreadScreenFocusTests: XCTestCase {
    // MARK: Return landing (RN createThreadFeedReturnTracker)

    private final class Feed {
        var tail = "m1|m1:5"
        var catchingUp = false
        var landings = 0
    }

    private func returnTracker(_ feed: Feed, _ clock: ManualFocusClock) -> ThreadFeedReturnTracker {
        ThreadFeedReturnTracker(
            clock: clock,
            tail: { feed.tail },
            catchingUp: { feed.catchingUp },
            landAtLatest: { feed.landings += 1 }
        )
    }

    func testReturningToANewerFeedLandsAtTheNewestMessage() {
        let feed = Feed(), clock = ManualFocusClock()
        let tracker = returnTracker(feed, clock)
        tracker.open()
        clock.advance(by: 2)
        tracker.leave(.screen)
        feed.tail = "m2|m2:9"
        tracker.returned(.screen)
        XCTAssertEqual(feed.landings, 1)
    }

    func testReturningToTheSameFeedKeepsThePlaceUntilTheResyncBringsRows() {
        let feed = Feed(), clock = ManualFocusClock()
        let tracker = returnTracker(feed, clock)
        tracker.leave(.screen)
        feed.catchingUp = true
        tracker.returned(.screen)
        XCTAssertEqual(feed.landings, 0, "nothing new: the reader keeps their place")
        clock.advance(by: 5)
        feed.tail = "m2|m2:3"
        tracker.tailChanged()
        XCTAssertEqual(feed.landings, 1, "rows the resync brings after the return land the reader at the newest")
    }

    func testTheReturnWindowClosesAMomentAfterTheThreadCaughtUp() {
        let feed = Feed(), clock = ManualFocusClock()
        let tracker = returnTracker(feed, clock)
        tracker.leave(.screen)
        tracker.returned(.screen)
        clock.advance(by: ThreadFeedReturnTracker.settleSeconds + 0.1)
        feed.tail = "m2|m2:3"
        tracker.tailChanged()
        XCTAssertEqual(feed.landings, 0)
    }

    func testTheReadersOwnScrollWinsOverTheReturn() {
        let feed = Feed(), clock = ManualFocusClock()
        let tracker = returnTracker(feed, clock)
        tracker.leave(.screen)
        feed.catchingUp = true
        tracker.returned(.screen)
        tracker.cancel()
        feed.tail = "m2|m2:3"
        tracker.tailChanged()
        XCTAssertEqual(feed.landings, 0)
    }

    func testAwayFromTheAppAndTheScreenReturnsOnlyWhenBothAreBack() {
        let feed = Feed(), clock = ManualFocusClock()
        let tracker = returnTracker(feed, clock)
        tracker.leave(.screen)
        tracker.leave(.app)
        feed.tail = "m2|m2:3"
        tracker.returned(.screen)
        XCTAssertEqual(feed.landings, 0)
        tracker.returned(.app)
        XCTAssertEqual(feed.landings, 1)
    }

    func testTheTailFollowsTheLastRowAndTheLatestMessagesLength() {
        let first = ThreadFeedReturnTracker.tailSignature(lastMessageID: "m1", lastMessageLength: 5)
        XCTAssertEqual(first, ThreadFeedReturnTracker.tailSignature(lastMessageID: "m1", lastMessageLength: 5))
        XCTAssertNotEqual(first, ThreadFeedReturnTracker.tailSignature(lastMessageID: "m1", lastMessageLength: 6))
        XCTAssertNotEqual(first, ThreadFeedReturnTracker.tailSignature(lastMessageID: "m2", lastMessageLength: 5))
        XCTAssertNotEqual(first, ThreadFeedReturnTracker.tailSignature(lastMessageID: "m1", lastMessageLength: 5, toolCallCount: 1),
                          "a new tool row under the same message is new")
        XCTAssertNotEqual(first, ThreadFeedReturnTracker.tailSignature(lastMessageID: "m1", lastMessageLength: 5, isWorking: true),
                          "a working row after the last message is new")
        XCTAssertEqual(ThreadFeedReturnTracker.tailSignature(lastMessageID: nil, lastMessageLength: 0), "")
    }

    // MARK: Visits (RN createThreadVisitTracker)

    private final class Visits {
        var dispatched: [Date?] = []
        var result = ThreadVisitTracker.VisitResult.recorded
    }

    private func visitTracker(_ visits: Visits, _ clock: ManualFocusClock) -> ThreadVisitTracker {
        ThreadVisitTracker(clock: clock) { visitedAt in
            visits.dispatched.append(visitedAt)
            return visits.result
        }
    }

    private func at(_ seconds: TimeInterval) -> Date { Date(timeIntervalSince1970: seconds) }

    private func drain() async {
        for _ in 0..<8 { await Task.yield() }
    }

    private func recordedVisits(_ client: PreviewGoatCoreClient) -> [String] {
        let state = PreviewThreadListState.state(for: client)
        return state.lock.withLock { state.visits.map(\.threadID) }
    }

    /// The visits recorded after `baseline`. The preview host answers after a short delay, so this waits up to five
    /// seconds for one (or half a second to see none). The preview list state is keyed by the client's object identity,
    /// which a new client can reuse in the same test process, so tests compare against a baseline.
    private func newVisits(_ client: PreviewGoatCoreClient, after baseline: Int, waitingForAny: Bool) async -> [String] {
        let deadline = Date().addingTimeInterval(waitingForAny ? 5 : 0.5)
        while true {
            let visits = Array(recordedVisits(client).dropFirst(baseline))
            if (waitingForAny && !visits.isEmpty) || Date() > deadline { return visits }
            try? await Task.sleep(nanoseconds: 20_000_000) // discipline-allow: test-fixed-sleep bounded poll for the preview host's reply
        }
    }

    private func shell(_ seconds: TimeInterval, running: Bool = false) -> ThreadVisitTracker.Shell {
        ThreadVisitTracker.Shell(updatedAt: Date(timeIntervalSince1970: seconds), isRunning: running)
    }

    func testShowingTheThreadIsOneVisitOnceItsShellArrives() async {
        let visits = Visits(), clock = ManualFocusClock()
        let tracker = visitTracker(visits, clock)
        tracker.start(nil)
        await drain()
        XCTAssertTrue(visits.dispatched.isEmpty)
        tracker.shellChanged(shell(100))
        await drain()
        XCTAssertEqual(visits.dispatched, [at(100)])
    }

    func testUpdatesWhileViewingAreVisitedAtMostEveryTenSeconds() async {
        let visits = Visits(), clock = ManualFocusClock()
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100, running: true))
        await drain()
        clock.advance(by: 3)
        tracker.shellChanged(shell(103, running: true))
        tracker.shellChanged(shell(104, running: true))
        await drain()
        XCTAssertEqual(visits.dispatched.count, 1, "a streaming run is not visited on every tick")
        clock.advance(by: ThreadVisitTracker.throttleSeconds)
        await drain()
        XCTAssertEqual(visits.dispatched.last, at(104))
        XCTAssertEqual(visits.dispatched.count, 2)
        tracker.shellChanged(shell(104, running: true))
        clock.advance(by: ThreadVisitTracker.throttleSeconds)
        await drain()
        XCTAssertEqual(visits.dispatched.count, 2, "an update already visited is not visited again")
    }

    func testAFinishedRunIsVisitedAtOnce() async {
        let visits = Visits(), clock = ManualFocusClock()
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100, running: true))
        await drain()
        clock.advance(by: 1)
        tracker.shellChanged(shell(101, running: false))
        await drain()
        XCTAssertEqual(visits.dispatched.last, at(101))
    }

    func testAFailedVisitIsTriedAgainOnTheNextUpdate() async {
        let visits = Visits(), clock = ManualFocusClock()
        visits.result = .failed
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100))
        await drain()
        visits.result = .recorded
        clock.advance(by: ThreadVisitTracker.throttleSeconds)
        tracker.shellChanged(shell(100))
        await drain()
        XCTAssertEqual(visits.dispatched.count, 2)
    }

    func testAStoppedTrackerVisitsNothing() async {
        let visits = Visits(), clock = ManualFocusClock()
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100))
        await drain()
        tracker.shellChanged(shell(101))
        tracker.stop()
        clock.advance(by: ThreadVisitTracker.throttleSeconds)
        await drain()
        XCTAssertEqual(visits.dispatched.count, 1)
    }

    /// RN refreshes the visited shell when a snooze ends on the shown thread and visits at the wake at once
    /// (`threadVisitTracker.ts:8-27`, `threadVisits.ts:190-197`).
    func testAWakeOnTheShownThreadIsVisitedAtOnceAtTheWake() async {
        let visits = Visits(), clock = ManualFocusClock()
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100))
        await drain()
        clock.advance(by: 1)
        tracker.woke(at: at(150))
        await drain()
        XCTAssertEqual(visits.dispatched, [at(100), at(150)])
        tracker.woke(at: at(150))
        await drain()
        XCTAssertEqual(visits.dispatched.count, 2, "the same wake is visited once")
    }

    /// The Threads tab offers no read action when the client does not serve the call; the screen does not keep trying.
    func testAClientWithoutTheReadCallStopsTheTracker() async {
        let visits = Visits(), clock = ManualFocusClock()
        visits.result = .unsupported
        let tracker = visitTracker(visits, clock)
        tracker.start(shell(100))
        await drain()
        clock.advance(by: ThreadVisitTracker.throttleSeconds)
        tracker.shellChanged(shell(200))
        await drain()
        XCTAssertEqual(visits.dispatched.count, 1)
    }

    /// RN visits at the wake when it is later than the last update (`threadVisits.ts:139-146`).
    func testTheVisitTimeIsTheLaterOfTheUpdateAndTheWake() {
        let update = Date(timeIntervalSince1970: 100), wake = Date(timeIntervalSince1970: 200)
        XCTAssertEqual(ThreadVisitTracker.visitedAt(updatedAt: update, wokeAt: wake), wake)
        XCTAssertEqual(ThreadVisitTracker.visitedAt(updatedAt: wake, wokeAt: update), wake)
        XCTAssertEqual(ThreadVisitTracker.visitedAt(updatedAt: update, wokeAt: nil), update)
        XCTAssertNil(ThreadVisitTracker.visitedAt(updatedAt: nil, wokeAt: nil))
    }

    // MARK: Pen active scope (RN claimPenActiveScope)

    private final class SurfaceClient: ThreadFocusSurfaceClient, @unchecked Sendable {
        var calls: [String] = []
        func focusThreadSurface(threadID: String, machineID: String?) { calls.append("focus \(threadID)") }
        func releaseThreadSurface() { calls.append("release") }
    }

    func testTheNewestClaimWinsAndReleasingItHandsTheScopeBack() {
        let client = SurfaceClient()
        let claims = ThreadFocusSurfaceClaims()
        let a = claims.claim(client, threadID: "a", machineID: nil)
        let b = claims.claim(client, threadID: "b", machineID: nil)
        claims.release(a)
        XCTAssertEqual(client.calls, ["focus a", "focus b"], "releasing a claim under the top one changes nothing")
        let c = claims.claim(client, threadID: "c", machineID: nil)
        claims.release(c)
        claims.release(b)
        XCTAssertEqual(client.calls, ["focus a", "focus b", "focus c", "focus b", "release"])
        claims.release(b)
        XCTAssertEqual(client.calls.count, 5, "release is idempotent")
    }

    // MARK: The screen's focus effects with the preview host

    func testOpeningAThreadVisitsIt() async {
        let client = PreviewGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ci-nightly", client: client)
        await viewModel.load()
        let focus = ThreadScreenFocusState(clock: ManualFocusClock(), claims: ThreadFocusSurfaceClaims())
        let baseline = recordedVisits(client).count
        focus.gain(viewModel: viewModel, isDraft: false, landAtLatest: {})
        let visited = await newVisits(client, after: baseline, waitingForAny: true)
        XCTAssertEqual(visited, ["thr-ci-nightly"])
    }

    func testADraftIsNotVisited() async {
        let client = PreviewGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ci-nightly", client: client)
        await viewModel.load()
        let focus = ThreadScreenFocusState(clock: ManualFocusClock(), claims: ThreadFocusSurfaceClaims())
        let baseline = recordedVisits(client).count
        focus.gain(viewModel: viewModel, isDraft: true, landAtLatest: {})
        let visited = await newVisits(client, after: baseline, waitingForAny: false)
        XCTAssertTrue(visited.isEmpty)
    }

    /// RN shows a loaded thread whatever its resync reports (`threadContentPresentation.ts:23-25`); nothing was saved,
    /// so "Saved, but failed" does not apply.
    func testAFailedRefreshOnReturnShowsNoSavedMessage() async {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        let focus = ThreadScreenFocusState(clock: ManualFocusClock(), claims: ThreadFocusSurfaceClaims())
        focus.gain(viewModel: viewModel, isDraft: true, landAtLatest: {})
        focus.lose()
        client.detailLoadError = GoatCoreError.rpcFailure(message: "host unreachable")
        focus.gain(viewModel: viewModel, isDraft: true, landAtLatest: {})
        for _ in 0..<40 { await Task.yield() }
        XCTAssertNil(viewModel.sendErrorMessage)
        guard case .loaded = viewModel.loadState else { return XCTFail("the loaded thread was replaced: \(viewModel.loadState)") }
    }

    func testAPlainRefreshFailureLeavesTheLoadedThread() async {
        let client = TestGoatCoreClient()
        let viewModel = ThreadDetailViewModel(threadID: "thr-ios-scaffold", client: client)
        await viewModel.load()
        client.detailLoadError = GoatCoreError.rpcFailure(message: "host unreachable")
        await viewModel.refreshSilently(afterSave: false)
        XCTAssertNil(viewModel.sendErrorMessage)
        await viewModel.refreshSilently()
        XCTAssertEqual(viewModel.sendErrorMessage, "Saved, but failed to refresh thread: host unreachable")
    }
}

/// A clock the test moves by hand; timers fire in order as it passes them.
@MainActor
final class ManualFocusClock: ThreadFocusClock {
    private(set) var now = Date(timeIntervalSince1970: 1_000)
    private var timers: [(fireAt: Date, id: Int, action: @MainActor () -> Void)] = []
    private var nextID = 0

    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) -> ThreadFocusTimer {
        nextID += 1
        let id = nextID
        timers.append((now.addingTimeInterval(seconds), id, action))
        return ThreadFocusTimer { [weak self] in self?.timers.removeAll { $0.id == id } }
    }

    func advance(by seconds: TimeInterval) {
        let target = now.addingTimeInterval(seconds)
        // Only `Date.<`: the macOS 27.2 / iOS 27 runtime lacks `Date.<=` and `Date.>=` (TrunkDateComparisonTests).
        while let next = timers.filter({ !(target < $0.fireAt) }).min(by: { $0.fireAt < $1.fireAt }) {
            timers.removeAll { $0.id == next.id }
            now = next.fireAt
            next.action()
        }
        now = target
    }
}
