import XCTest
@testable import GoatMobileiOSCore

/// RN holds the next Pen attempt behind the cancel of the last one: `cancelRunningPenController` chains each cancel into
/// `pendingCancelRef` (ConnectionsNewRouteScreen.tsx:182, 234-245), Scan again and Cancel chain the discard after it
/// (:513-519), and `startPenPairing` awaits it before dialling (:410-411). Since #6748 the cancel closes the attempt on the
/// wire, so a new attempt dialled while it runs can race it.
@MainActor
final class PenPairingAwaitedCancelTests: XCTestCase {
    private func model(_ pen: SpyPenPairingService) async -> PairingViewModel {
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await model.load()
        return model
    }

    private let first = "goat2://pair?pen=" + String(repeating: "A", count: 120)
    private let second = "goat2://pair?pen=" + String(repeating: "B", count: 120)

    func testANewAttemptAfterCancelWaitsForTheCancelToFinish() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()
        XCTAssertEqual(pen.pairCalls.count, 1)

        pen.holdCancel = true
        model.penCancel()
        await pen.waitForCancel()
        model.penLinkChanged(second)
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(pen.pairCalls.count, 1, "the second attempt does not dial while the cancel is still running")

        pen.releaseCancel()
        for _ in 0..<200 where pen.pairCalls.count < 2 { await Task.yield() }
        XCTAssertEqual(pen.pairCalls.count, 2, "it dials once the cancel is done")
        pen.release()
        model.teardown()
    }

    func testANewAttemptAfterScanAgainWaitsForTheCancelToFinish() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()

        pen.holdCancel = true
        model.penScanAgain()
        await pen.waitForCancel()
        XCTAssertEqual(pen.cancelCalls, [false], "Scan again keeps a pending machine")
        model.penLinkChanged(second)
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(pen.pairCalls.count, 1)

        pen.releaseCancel()
        for _ in 0..<200 where pen.pairCalls.count < 2 { await Task.yield() }
        XCTAssertEqual(pen.pairCalls.count, 2)
        pen.release()
        model.teardown()
    }

    /// Cancel discards a stuck machine only after the cancel finished (:513-519).
    func testCancelDiscardsOnlyAfterTheCancelFinished() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()

        pen.holdCancel = true
        model.penCancel()
        await pen.waitForCancel()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(pen.cancelLog, ["cancel"], "no discard while the cancel runs")
        pen.releaseCancel()
        await model.pendingPenCancel?.value
        XCTAssertEqual(pen.cancelLog, ["cancel", "cancelled", "discard"])
        pen.release()
    }

    /// Two links in quick succession while an attempt runs: one cancel of the running attempt, and only the last link
    /// dials (:409-417).
    func testOnlyTheLastOfTwoQuickLinksDials() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        let third = "goat2://pair?pen=" + String(repeating: "C", count: 120)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()

        pen.holdCancel = true
        model.penLinkChanged(second)
        model.penLinkChanged(third)
        await pen.waitForCancel()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(pen.pairCalls.count, 1, "nothing dials while the running attempt is being cancelled")
        pen.releaseCancel()
        for _ in 0..<200 where pen.pairCalls.count < 2 { await Task.yield() }
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(pen.cancelCalls.count, 1, "the running attempt is cancelled once")
        XCTAssertEqual(pen.pairCalls.count, 2)
        XCTAssertEqual(pen.pairCalls.last, third, "only the last link dials")
        pen.release()
        model.teardown()
    }

    /// Leaving during a held cancel ends the waiting attempt without dialling it.
    func testLeavingWhileACancelRunsNeverDialsTheWaitingAttempt() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()

        pen.holdCancel = true
        model.penLinkChanged(second)
        await pen.waitForCancel()
        model.teardown()
        pen.releaseCancel()
        await model.activePenTask?.value
        XCTAssertEqual(pen.pairCalls.count, 1, "the attempt that waited for the cancel is stale after leaving")
        pen.release()
    }

    /// With #6748 the live cancel closes the attempt's host handle. A new link while a live attempt is open closes that
    /// handle once, and the new attempt opens only after the close (RN :234-245, :410-411).
    func testANewLinkClosesTheLiveHandleOnceBeforeTheNextAttemptOpens() async throws {
        let live = PenFieldPairingStatesTests.HeldLive()
        let client = PreviewGoatCoreClient()
        let model = PairingViewModel(
            client: GoatCorePairingClient(client), identity: .preview, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: GoatCorePenPairingService(client: client, live: live, previewSettle: .seconds(5)),
                approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await model.load()
        model.penLinkChanged(first)
        for _ in 0..<200 where !live.holding { await Task.yield() }
        XCTAssertEqual(live.wire, ["open A"])
        let cancelsWhileAIsOpen = live.cancelCalls

        model.penLinkChanged(second)
        for _ in 0..<400 where !live.wire.contains("open B") { await Task.yield() }
        XCTAssertEqual(live.wire, ["open A", "close A", "open B"], "one close, then the next attempt")
        XCTAssertEqual(
            live.cancelCalls - cancelsWhileAIsOpen, 1,
            "the new attempt does not cancel again after the awaited cancel (#6755 review P2)"
        )
        XCTAssertEqual(model.displayedPenView, .requesting, "the new attempt is the one on screen")

        model.teardown()
        await model.activePenTask?.value
        XCTAssertEqual(live.wire, ["open A", "close A", "open B", "close B"], "leaving closes the open handle")
    }
}
