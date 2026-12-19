import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavioral tests for Round-2 P1-B (editor guarded sheet dismissal)
/// and P1-A (app-scope undo worker and launch interruption notice).
@Suite("Settings Memory round-2 editor and app-scope undo")
@MainActor
struct SettingsMemoryRound2EditorAndUndoTests {
    private let legacyEnvID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"
    private let memoryID = "00000000-0000-4000-8000-000000000002"

    private var legacyMachine: SettingsMachineRecord {
        SettingsMachineRecord(id: legacyEnvID, label: "Legacy Mac", status: .online)
    }

    /// P1-B: MemoryEditor.tsx:160-200 disables interactive dismiss while dirty or saving
    /// and routes sheet dismissal through guardedClose with RN's discard confirm and saving alert.
    @Test func legacyEditorSheetDismissalUsesGuardedCloseAndBlocksSwipeDown() async throws {
        final class SaveGate: @unchecked Sendable {
            private let lock = NSLock()
            var continuation: CheckedContinuation<GoatCoreLegacyMemoryMutationReceipt, any Error>?
            var waiting = false

            func suspend(_ cont: CheckedContinuation<GoatCoreLegacyMemoryMutationReceipt, any Error>) {
                lock.withLock {
                    continuation = cont
                    waiting = true
                }
            }

            func isWaiting() -> Bool { lock.withLock { waiting } }

            func release(_ receipt: GoatCoreLegacyMemoryMutationReceipt) {
                let cont = lock.withLock { () -> CheckedContinuation<GoatCoreLegacyMemoryMutationReceipt, any Error>? in
                    let current = continuation
                    continuation = nil
                    return current
                }
                cont?.resume(returning: receipt)
            }
        }

        let client = ControlledMemoryTestClient()
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "memorySpaceId": spaceID,
                "memoryId": memoryID,
            ],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        let legacy = try #require(route.legacy)
        let detail = try #require(legacy.detail)

        // 1. Clean edit editor allows swipe-down and closes immediately.
        detail.beginEdit()
        let cleanEditor = try #require(route.activeLegacyEditor)
        #expect(cleanEditor.blocksInteractiveDismiss == false)
        #expect(route.requestDismissLegacyEditor() == .closeImmediately)
        #expect(route.activeLegacyEditor == nil)

        // 2. Dirty edit editor disables swipe-down, keeps unsaved text, and shows discard confirm.
        detail.beginEdit()
        let dirtyEditor = try #require(route.activeLegacyEditor)
        dirtyEditor.updateText("Unsaved edited text")
        #expect(dirtyEditor.blocksInteractiveDismiss == true)
        #expect(route.requestDismissLegacyEditor() == .confirmDiscard)
        #expect(route.activeLegacyEditor === dirtyEditor)
        #expect(dirtyEditor.showingDiscardConfirm == true)
        #expect(dirtyEditor.text == "Unsaved edited text")
        dirtyEditor.discardAndClose()
        #expect(route.activeLegacyEditor == nil)

        // 3. Pending save disables swipe-down and blocks dismissal with RN's saving alert.
        let saveGate = SaveGate()
        client.upsertLegacyMemoryHandler = { _, _ in
            try await withCheckedThrowingContinuation { cont in
                saveGate.suspend(cont)
            }
        }
        detail.beginEdit()
        let savingEditor = try #require(route.activeLegacyEditor)
        savingEditor.updateText("Pending save text")
        let saveTask = Task { @MainActor in
            await savingEditor.save()
        }
        defer {
            saveGate.release(GoatCoreLegacyMemoryMutationReceipt(
                operationId: "op-cancel",
                memoryId: memoryID,
                outcome: "accepted",
                revisionId: "rev-cancel",
                pendingSync: false
            ))
            saveTask.cancel()
        }
        let saveDeadline = ContinuousClock.now.advanced(by: .seconds(2))
        while !saveGate.isWaiting() && ContinuousClock.now < saveDeadline {
            // discipline-allow: test-fixed-sleep Bounded polling for in-process save RPC suspension; no child process.
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(savingEditor.pending == true)
        #expect(savingEditor.blocksInteractiveDismiss == true)
        #expect(route.requestDismissLegacyEditor() == .blockWhileSaving)
        #expect(route.activeLegacyEditor === savingEditor)
        #expect(savingEditor.showingSavingAlert == true)
        saveGate.release(GoatCoreLegacyMemoryMutationReceipt(
            operationId: savingEditor.activeOperationID ?? "op-1",
            memoryId: memoryID,
            outcome: "accepted",
            revisionId: "rev-saved",
            pendingSync: false
        ))
        await saveTask.value
        #expect(route.activeLegacyEditor == nil)

        // 4. Create editor also guards unsaved draft on sheet dismissal.
        legacy.closeDetail()
        legacy.beginCreate()
        let createEditor = try #require(route.activeLegacyEditor)
        #expect(createEditor.blocksInteractiveDismiss == false)
        createEditor.updateText("Unsaved new memory")
        #expect(createEditor.blocksInteractiveDismiss == true)
        #expect(route.requestDismissLegacyEditor() == .confirmDiscard)
        #expect(route.activeLegacyEditor === createEditor)
        #expect(createEditor.showingDiscardConfirm == true)
        createEditor.discardAndClose()
        #expect(route.activeLegacyEditor == nil)
    }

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
