import XCTest
@testable import GoatMobileiOSCore

/// Live run of #6720 on a demo build: typing a Pen link into the Pen field starts an attempt on every edit that forms a
/// valid link, as RN's `handlePenLinkChange` does (`ConnectionsNewRouteScreen.tsx:649-657`). On a real host each new
/// attempt supersedes the last; the preview client answered at once, so the demo kept one machine per keystroke. A
/// superseded attempt must never pair.
@MainActor
final class PenPairingSupersedeTests: XCTestCase {
    private func linkMachines(_ client: PreviewGoatCoreClient) async throws -> [MachineSummary] {
        try await client.loadWorkspaceSnapshot().machines.filter { $0.name == "Paired via Link" }
    }

    func testTypingALinkKeystrokeByKeystrokePairsOnce() async throws {
        let client = PreviewGoatCoreClient()
        let model = PairingViewModel(
            client: GoatCorePairingClient(client), identity: .preview, route: AddEnvironmentRoute(),
            services: PairingServices(
                pen: GoatCorePenPairingService(client: client, previewSettle: .milliseconds(300)),
                approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                hubStore: SpyHubStore(), isNetworkOffline: { false }
            )
        )
        await model.load()
        var typed = "goat2://pair?pen="
        for character in String(repeating: "B", count: 6) {
            typed.append(character)
            model.penLinkChanged(typed)
            for _ in 0..<5 { await Task.yield() }
        }
        await model.activePenTask?.value
        let paired = try await linkMachines(client)
        XCTAssertEqual(paired.count, 1, "one machine for the whole link, not one per keystroke")
    }

    func testACancelledAttemptNeverPairsEvenWhenANewOneStarts() async throws {
        let client = PreviewGoatCoreClient()
        let pen = GoatCorePenPairingService(client: client, previewSettle: .milliseconds(300))
        let first = Task { try await pen.pair(payload: "goat2://pair?pen=AAAA", onView: { _ in }) }
        for _ in 0..<5 { await Task.yield() }
        await pen.cancelActivePairing(discardPending: true)
        let second = Task { try await pen.pair(payload: "goat2://pair?pen=BBBBBB", onView: { _ in }) }
        let firstResult = try await first.value
        let secondResult = try await second.value
        XCTAssertNil(firstResult, "the cancelled attempt ends without pairing")
        XCTAssertNotNil(secondResult)
        let paired = try await linkMachines(client)
        XCTAssertEqual(paired.count, 1)
    }
}
