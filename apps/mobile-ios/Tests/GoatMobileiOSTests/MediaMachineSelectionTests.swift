import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T2b-03, P7T1a-12): Media Studio's machine is the shared selection (AccountMenuPopover.tsx:155-162),
/// so All machines clears it, and a late machine switch cannot bring an old pick back.
@MainActor
final class MediaMachineSelectionTests: XCTestCase {
    private func workspace() async throws -> (WorkspaceViewModel, String) {
        let suite = "goat.pass7.media.\(UUID().uuidString)"
        let store = FleetUIStore(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, fleetUI: store)
        await workspace.refresh()
        XCTAssertGreaterThan(workspace.snapshot?.machines.count ?? 0, 1, "fixture needs two machines")
        return (workspace, suite)
    }

    func testAllMachinesClearsTheMediaStudioMachine() async throws {
        let (workspace, suite) = try await workspace()
        defer { UserDefaults().removePersistentDomain(forName: suite) }
        let machineID = try XCTUnwrap(workspace.snapshot?.machines.last?.id)
        workspace.fleetUI.recordPick(machineID, from: .threads)
        await workspace.selectMachine(id: machineID)
        XCTAssertEqual(workspace.selectedMediaMachine?.id, machineID)
        workspace.fleetUI.recordPick(nil, from: .threads)
        XCTAssertNil(workspace.selectedMediaMachine)
    }

    func testALateMachineSwitchDoesNotUndoAllMachines() async throws {
        let suite = "goat.pass7.media.\(UUID().uuidString)"
        defer { UserDefaults().removePersistentDomain(forName: suite) }
        let client = TestGoatCoreClient()
        let gate = ResponseGate()
        client.beforeSelectMachineResponse = { await gate.hold() }
        let store = FleetUIStore(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)))
        let workspace = WorkspaceViewModel(client: client, identity: .preview, fleetUI: store)
        await workspace.refresh()
        let machineID = try XCTUnwrap(workspace.snapshot?.machines.last?.id)

        workspace.fleetUI.recordPick(machineID, from: .threads)
        let pending = Task { await workspace.selectMachine(id: machineID) }
        await gate.waitUntilHeld()
        workspace.fleetUI.recordPick(nil, from: .threads)
        await gate.release()
        await pending.value

        XCTAssertEqual(workspace.snapshot?.activeMachine?.id, machineID, "the switch did finish after All machines")
        XCTAssertNil(workspace.fleetUI.selectedEnvironmentId)
        XCTAssertNil(workspace.selectedMediaMachine)
    }
}

/// Holds one response in flight until the test releases it.
private actor ResponseGate {
    private var held: CheckedContinuation<Void, Never>?
    private var heldWaiters: [CheckedContinuation<Void, Never>] = []

    func hold() async {
        await withCheckedContinuation { continuation in
            held = continuation
            heldWaiters.forEach { $0.resume() }
            heldWaiters.removeAll()
        }
    }

    func waitUntilHeld() async {
        if held != nil { return }
        await withCheckedContinuation { heldWaiters.append($0) }
    }

    func release() {
        held?.resume()
        held = nil
    }
}
