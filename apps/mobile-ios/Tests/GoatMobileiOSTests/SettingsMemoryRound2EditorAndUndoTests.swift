import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavioral tests for Round-2 P1-B (editor guarded sheet dismissal)
/// and P1-A (app-scope undo worker and launch interruption notice).
@Suite("Settings Memory round-2 editor and app-scope undo")
@MainActor
struct SettingsMemoryRound2EditorAndUndoTests {
    /// P1-A: InterruptedMemoryUndoNotice.tsx:12-39 runs the interruption notice check at app launch
    /// and executes a queued restore in the background when the host reconnects with Memory closed.
    @Test func appScopeUndoCoordinatorRestoresOnReconnectWithRouteClosedAndShowsLaunchNotice() async throws {
        let machineID = "goat2-app-scope"

        // 1. Persisted interruption notice surfaces at app launch without opening Memory.
        let restartStore = InMemorySettingsMemoryUndoStore()
        let priorQueue = SettingsMemoryUndoQueue(store: restartStore)
        try priorQueue.queue(SettingsMemoryQueuedUndo(
            environmentID: machineID,
            path: "USER.md",
            content: "Prior body",
            deviceID: "device-1",
            machine: "Studio"
        ))
        let launchedQueue = SettingsMemoryUndoQueue(store: restartStore)
        let launchClient = ControlledMemoryTestClient()
        let launchCoordinator = SettingsMemoryUndoCoordinator(undoQueue: launchedQueue)
        launchCoordinator.start(client: launchClient, onlineMachineIDs: [])
        defer { launchCoordinator.stop() }

        #expect(try restartStore.getNoticeData(forKey: SettingsMemoryUndoQueue.storageKey) == nil)
        #expect(launchCoordinator.alert == SettingsMemoryUndoAlert(
            title: "Memory restore interrupted",
            message: "GOAT closed before the restore of USER.md was confirmed. Check Studio and remove it again if needed."
        ))

        // 2. With Memory closed and host initially offline, reconnecting runs the queued restore automatically.
        let bgClient = ControlledMemoryTestClient()
        let original = try await bgClient.readMemoryFile(environmentID: machineID, path: "USER.md", includeHistory: false)
        _ = try await bgClient.removeMemoryFile(environmentID: machineID, path: original.path, baseRevision: original.revision)
        let bgQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        let bgCoordinator = SettingsMemoryUndoCoordinator(undoQueue: bgQueue)
        bgCoordinator.start(client: bgClient, onlineMachineIDs: [])
        defer { bgCoordinator.stop() }

        let leave = bgQueue.enterScreen(environmentID: machineID)
        try bgQueue.queue(SettingsMemoryQueuedUndo(
            environmentID: machineID,
            path: "USER.md",
            content: original.content,
            deviceID: "device-1",
            machine: "Studio"
        ))
        // Reconnecting while Memory is still open must NOT run the background worker.
        bgCoordinator.updateOnlineMachines([machineID])
        await bgCoordinator.waitForBackgroundWorker()
        #expect(bgQueue.read() != nil)

        // Go offline and leave Memory; queued restore waits without failing.
        bgCoordinator.updateOnlineMachines([])
        leave()
        await bgCoordinator.waitForBackgroundWorker()
        #expect(bgQueue.read() != nil)
        #expect(bgQueue.read()?.failed == false)

        // Host reconnects while Memory remains closed -> background worker restores USER.md.
        bgCoordinator.updateOnlineMachines([machineID])
        await bgCoordinator.waitForBackgroundWorker()

        #expect(bgQueue.read() == nil)
        #expect(bgCoordinator.alert == SettingsMemoryUndoAlert(title: "Memory", message: "Restored USER.md"))
        let restored = try await bgClient.readMemoryFile(environmentID: machineID, path: "USER.md", includeHistory: false)
        #expect(restored.content == original.content)
    }
}
