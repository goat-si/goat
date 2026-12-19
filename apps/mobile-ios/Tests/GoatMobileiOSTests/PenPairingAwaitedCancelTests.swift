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
}
