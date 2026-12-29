import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory review fixes")
@MainActor
struct SettingsMemoryReviewFixesTests {

    /// P1-2: MemoryV2Screen.tsx:579-588 adopts a queued restore when the snapshot's deviceID matches
    /// after reopening the route, and reconciles (replaying pending or showing failed queued state).
    @Test func reopeningRouteWithQueuedRestoreAdoptsAndReconciles() async throws {
        let client = ControlledMemoryTestClient()
        let machine = SettingsMachineRecord(id: "goat2-reopen", label: "Studio", status: .online)
        client.accessSnapshotOverride[machine.id] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true
        )
        let store = InMemorySettingsMemoryUndoStore()
        let undoQueue = SettingsMemoryUndoQueue(store: store)

        // Remove USER.md and queue an offline restore for device-1, then close the route.
        let original = try await client.readMemoryFile(environmentID: machine.id, path: "USER.md", includeHistory: false)
        _ = try await client.removeMemoryFile(environmentID: machine.id, path: original.path, baseRevision: original.revision)
        try undoQueue.queue(SettingsMemoryQueuedUndo(
            environmentID: machine.id,
            path: "USER.md",
            content: original.content,
            deviceID: "device-1",
            machine: "Studio"
        ))

        // Reopen the route: v2 starts without a snapshot, then receives device-1 via applyUpdate.
        let reopened = SettingsMemoryRouteViewModel(
            params: ["environmentId": machine.id],
            machines: [machine],
            client: client,
            undoQueue: undoQueue
        )
        await reopened.load()
        defer { reopened.stop() }

        #expect(undoQueue.read() == nil)
        #expect(reopened.v2.undo == nil)
        #expect(reopened.v2.notice == "Restored USER.md")
        let restored = try await client.readMemoryFile(environmentID: machine.id, path: "USER.md", includeHistory: false)
        #expect(restored.content == original.content)

        // Reopen with a failed queued restore: must adopt and surface failed queued state without auto-replaying.
        let failedStore = InMemorySettingsMemoryUndoStore()
        let failedQueue = SettingsMemoryUndoQueue(store: failedStore)
        try failedQueue.queue(SettingsMemoryQueuedUndo(
            environmentID: machine.id,
            path: "USER.md",
            content: original.content,
            deviceID: "device-1",
            machine: "Studio"
        ))
        failedQueue.fail()

        let reopenedFailed = SettingsMemoryRouteViewModel(
            params: ["environmentId": machine.id],
            machines: [machine],
            client: client,
            undoQueue: failedQueue
        )
        await reopenedFailed.load()
        defer { reopenedFailed.stop() }

        #expect(reopenedFailed.v2.undo?.path == "USER.md")
        #expect(reopenedFailed.v2.undo?.queued == true)
        #expect(reopenedFailed.v2.undo?.failed == true)
    }

    /// P1-2: InterruptedMemoryUndoNotice.tsx:17-22 consumes the persisted undo notice after an app restart.
    @Test func appRestartWithPersistedUndoNoticeConsumesInterruptedNotice() async throws {
        let client = ControlledMemoryTestClient()
        let machine = SettingsMachineRecord(id: "goat2-restart", label: "Studio", status: .online)
        client.accessSnapshotOverride[machine.id] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true
        )
        let store = InMemorySettingsMemoryUndoStore()
        let beforeRestart = SettingsMemoryUndoQueue(store: store)
        try beforeRestart.queue(SettingsMemoryQueuedUndo(
            environmentID: machine.id,
            path: "USER.md",
            content: "Synthetic memory body",
            deviceID: "device-1",
            machine: "Studio"
        ))

        // Fresh queue with the same store simulates an app restart (in-memory queued entry lost, notice persisted).
        let afterRestart = SettingsMemoryUndoQueue(store: store)
        let route = SettingsMemoryRouteViewModel(
            params: ["environmentId": machine.id],
            machines: [machine],
            client: client,
            undoQueue: afterRestart
        )
        await route.load()
        defer { route.stop() }

        #expect(try store.getNoticeData(forKey: SettingsMemoryUndoQueue.storageKey) == nil)
        #expect(route.interruptedUndoAlert == SettingsMemoryUndoAlert(
            title: "Memory restore interrupted",
            message: "GOAT closed before the restore of USER.md was confirmed. Check Studio and remove it again if needed."
        ))
        route.dismissInterruptedUndoAlert()
        #expect(route.interruptedUndoAlert == nil)

        // Corrupt persisted notice produces RN's unavailable alert (InterruptedMemoryUndoNotice.tsx:20).
        let corruptStore = InMemorySettingsMemoryUndoStore()
        try corruptStore.setNoticeData(Data("not-json".utf8), forKey: SettingsMemoryUndoQueue.storageKey)
        let coordinator = SettingsMemoryUndoCoordinator(undoQueue: SettingsMemoryUndoQueue(store: corruptStore))
        coordinator.checkInterrupted()
        #expect(coordinator.alert == SettingsMemoryUndoAlert(
            title: "Memory restore notice unavailable",
            message: "Could not read the interrupted restore notice. Restart GOAT to try again."
        ))

        // Background restore runs while no screen is mounted, and skips while a screen is active.
        let bgClient = ControlledMemoryTestClient()
        let bgMachine = SettingsMachineRecord(id: "goat2-bg", label: "Studio", status: .online)
        let original = try await bgClient.readMemoryFile(environmentID: bgMachine.id, path: "USER.md", includeHistory: false)
        _ = try await bgClient.removeMemoryFile(environmentID: bgMachine.id, path: original.path, baseRevision: original.revision)
        let bgQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        try bgQueue.queue(SettingsMemoryQueuedUndo(
            environmentID: bgMachine.id, path: "USER.md", content: original.content, deviceID: "device-1", machine: "Studio"
        ))
        let leave = bgQueue.enterScreen(environmentID: bgMachine.id)
        let bgCoordinator = SettingsMemoryUndoCoordinator(undoQueue: bgQueue)
        await bgCoordinator.runBackgroundRestoreIfNeeded(client: bgClient)
        #expect(bgQueue.read() != nil) // skipped while screen is active
        leave()
        await bgCoordinator.runBackgroundRestoreIfNeeded(client: bgClient)
        #expect(bgQueue.read() == nil)
        #expect(bgCoordinator.alert == SettingsMemoryUndoAlert(title: "Memory", message: "Restored USER.md"))
        let restored = try await bgClient.readMemoryFile(environmentID: bgMachine.id, path: "USER.md", includeHistory: false)
        #expect(restored.content == original.content)
    }
}
