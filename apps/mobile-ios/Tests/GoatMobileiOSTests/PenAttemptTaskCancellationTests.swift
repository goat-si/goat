import XCTest
@testable import GoatMobileiOSCore

/// P18C-01 (parity pass 18): a superseded or abandoned attempt's view-model task is cancelled, so it stops instead of
/// running to its end while the service ignores its result. A new attempt, Cancel, Scan again and leaving the page all
/// make the running attempt stale (RN penAttemptRef, ConnectionsNewRouteScreen.tsx:390-412, :247-253).
@MainActor
final class PenAttemptTaskCancellationTests: XCTestCase {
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

    func testANewAttemptCancelsTheOldAttemptsTask() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()
        let old = try XCTUnwrap(model.activePenTask)

        model.penLinkChanged(second)
        XCTAssertTrue(old.isCancelled, "the superseded attempt's task is cancelled when the new one starts")
        pen.release()
        await old.value
        XCTAssertEqual(pen.cancelledWhenReleased.first, true, "and the old attempt observes it")
        model.teardown()
    }

    func testLeavingThePageCancelsTheRunningAttemptsTask() async throws {
        let pen = SpyPenPairingService(script: [.requesting], hold: true)
        let model = await model(pen)
        model.penLinkChanged(first)
        await pen.waitUntilHolding()
        let task = try XCTUnwrap(model.activePenTask)

        model.teardown()
        XCTAssertTrue(task.isCancelled)
        pen.release()
        await task.value
        XCTAssertEqual(pen.cancelledWhenReleased, [true])
    }

    func testCancelAndScanAgainCancelTheRunningAttemptsTask() async throws {
        for leave in ["cancel", "scanAgain"] {
            let pen = SpyPenPairingService(script: [.requesting], hold: true)
            let model = await model(pen)
            model.penLinkChanged(first)
            await pen.waitUntilHolding()
            let task = try XCTUnwrap(model.activePenTask)

            if leave == "cancel" { model.penCancel() } else { model.penScanAgain() }
            XCTAssertTrue(task.isCancelled, leave)
            pen.release()
            await task.value
            model.teardown()
        }
    }

    func testAnAttemptThatFinishesIsNotCancelled() async throws {
        let pen = SpyPenPairingService(script: [.requesting], final: .paired(machineNodeId: "m1"))
        let model = await model(pen)
        model.penLinkChanged(first)
        let task = try XCTUnwrap(model.activePenTask)
        await task.value
        XCTAssertFalse(task.isCancelled)
        XCTAssertEqual(model.penView, .paired(machineNodeId: "m1"))
    }
}
