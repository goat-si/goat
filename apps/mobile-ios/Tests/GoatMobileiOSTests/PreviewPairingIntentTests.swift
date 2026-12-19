import XCTest
@testable import GoatMobileiOSCore

/// P20Q-02 (parity pass 20): on the demo build a pairing must keep earlier machines under 'add-server' and replace the
/// hub only under 'change-hub', as RN does (connectHubIntent.ts:6,49; penHubPairing.ts:47; connection/storage.ts:57-73).
/// This runs the demo's real wiring: PreviewGoatCoreClient with the shipping pairing services.
@MainActor
final class PreviewPairingIntentTests: XCTestCase {
    private func pair(intent: ConnectHubIntent, link: String) async throws -> (before: [String], hub: String?, after: [String]) {
        let client = PreviewGoatCoreClient()
        let start = try await client.loadWorkspaceSnapshot()
        let model = PairingViewModel(client: client, identity: .preview, route: AddEnvironmentRoute(intent: intent))
        await model.load()
        model.penLinkChanged(link)
        await model.activePenTask?.value
        XCTAssertEqual(model.displayedPenView.map { if case .paired = $0 { true } else { false } }, true, "\(intent) paired")
        let end = try await client.loadWorkspaceSnapshot()
        model.teardown()
        return (start.machines.map(\.id), start.activeMachine?.id, end.machines.map(\.id))
    }

    func testAddServerKeepsEveryEarlierMachine() async throws {
        let run = try await pair(intent: .addServer, link: "goat2://pair?pen=intentAdd")
        XCTAssertEqual(run.after.count, run.before.count + 1, "one machine added")
        XCTAssertTrue(Set(run.before).isSubset(of: Set(run.after)), "earlier machines stay beside the new one")
    }

    func testChangeHubReplacesOnlyTheHub() async throws {
        let run = try await pair(intent: .changeHub, link: "goat2://pair?pen=intentChange")
        let hub = try XCTUnwrap(run.hub)
        XCTAssertFalse(run.after.contains(hub), "the old hub is removed after the new one connects")
        XCTAssertEqual(run.after.count, run.before.count, "one in, one out")
        XCTAssertTrue(Set(run.before.filter { $0 != hub }).isSubset(of: Set(run.after)), "the other machines stay")
    }
}
