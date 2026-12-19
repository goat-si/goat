import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Independent fix-check on 3f318096ca, two P1s.
@MainActor
@Suite("Settings Memory fix-check: re-grant and claimed restore")
struct SettingsMemoryFixCheckTests {
    private let legacyEnvID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"
    private var legacyMachine: SettingsMachineRecord { SettingsMachineRecord(id: legacyEnvID, label: "Studio", status: .online) }

    private func access(_ permissions: [String]) -> GoatCoreLegacyMemoryAccessSnapshot {
        GoatCoreLegacyMemoryAccessSnapshot(authenticated: true, permissions: permissions, proxiedByHub: false, isGoat2Pen: false)
    }

    private func waitUntil(_ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !condition() && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of in-process streams; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    /// P1-1: SettingsMemoryRouteScreen.tsx:260-271 keys the connected view on permissions, so read access granted
    /// again brings back sync status, the browser and the write controls.
    @Test func regrantingReadBringsBackTheBrowserAndWriteControls() async throws {
        let client = ControlledMemoryTestClient(legacyMemoryFixture: .resolutionHistory)
        client.accessSnapshotOverride[legacyEnvID] = access(["memory:read", "memory:write", "settings:write"])
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": legacyEnvID, "memorySpaceId": spaceID],
                                                 machines: [legacyMachine], client: client)
        await route.load()
        defer { route.stop() }
        try await waitUntil { route.legacy?.page != nil && route.legacy?.memoryEnabled == true }
        #expect(route.legacy?.memoryEnabled == true)

        client.emitAccess(access(["memory:write", "settings:write"]), for: legacyEnvID)
        try await waitUntil { route.legacy?.permissions.canRead == false }
        #expect(route.legacy?.status == nil)

        client.emitAccess(access(["memory:read", "memory:write", "settings:write"]), for: legacyEnvID)
        try await waitUntil { route.legacy?.page != nil && route.legacy?.memoryEnabled == true }
        #expect(route.state == .legacyConnected)
        #expect(route.legacy?.permissions.canRead == true)
        #expect(route.legacy?.status != nil)
        #expect(route.legacy?.memoryEnabled == true)
        #expect(route.legacy?.showsBrowser == true)
        #expect(route.legacy?.page != nil)
    }

    /// P1-1: a session that first had only write access gets the browser once read is granted.
    @Test func firstReadGrantAfterWriteOnlyLoadsTheBrowser() async throws {
        let client = ControlledMemoryTestClient(legacyMemoryFixture: .resolutionHistory)
        client.accessSnapshotOverride[legacyEnvID] = access(["memory:write", "settings:write"])
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": legacyEnvID, "memorySpaceId": spaceID],
                                                 machines: [legacyMachine], client: client)
        await route.load()
        defer { route.stop() }
        try await waitUntil { route.state == .legacyConnected }
        #expect(route.legacy?.showsBrowser == false)

        client.emitAccess(access(["memory:read", "memory:write", "settings:write"]), for: legacyEnvID)
        try await waitUntil { route.legacy?.page != nil && route.legacy?.memoryEnabled == true }
        #expect(route.legacy?.status != nil)
        #expect(route.legacy?.memoryEnabled == true)
        #expect(route.legacy?.page != nil)
    }

    /// P1-2: InterruptedMemoryUndoNotice.tsx:47-52 aborts only the status watch, never a claimed write. Opening
    /// Memory while the background restore writes must not cancel it and start the same write again.
    @Test func reconcilingDuringAClaimedWriteRunsTheRestoreExactlyOnce() async throws {
        let client = ControlledMemoryTestClient()
        let machine = SettingsMachineRecord(id: "goat2-bg", label: "Studio", status: .online)
        let original = try await client.readMemoryFile(environmentID: machine.id, path: "USER.md", includeHistory: false)
        _ = try await client.removeMemoryFile(environmentID: machine.id, path: original.path, baseRevision: original.revision)
        let release = AsyncStream<Void>.makeStream()
        client.writeMemoryFileGate = { for await _ in release.stream { break } }
        let queue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        try queue.queue(SettingsMemoryQueuedUndo(
            environmentID: machine.id, path: "USER.md", content: original.content, deviceID: "device-1", machine: "Studio"
        ))
        let coordinator = SettingsMemoryUndoCoordinator(undoQueue: queue)
        coordinator.start(client: client, onlineMachineIDs: [machine.id])
        defer { coordinator.stop() }
        try await waitUntil { client.writeMemoryFileCallCount == 1 }
        #expect(client.writeMemoryFileCallCount == 1)

        // The screen opens (reconcile) and the computer drops and comes back while the write is claimed.
        let leave = queue.enterScreen(environmentID: machine.id)
        coordinator.updateOnlineMachines([])
        coordinator.updateOnlineMachines([machine.id])
        leave()
        release.continuation.yield()
        try await waitUntil { queue.read() == nil }
        await coordinator.waitForBackgroundWorker()
        #expect(queue.read() == nil)
        #expect(client.writeMemoryFileCallCount == 1)
        let restored = try await client.readMemoryFile(environmentID: machine.id, path: "USER.md", includeHistory: false)
        #expect(restored.content == original.content)
    }
}
