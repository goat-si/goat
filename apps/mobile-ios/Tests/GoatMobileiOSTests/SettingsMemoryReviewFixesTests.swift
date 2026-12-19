import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory review fixes")
@MainActor
struct SettingsMemoryReviewFixesTests {
    private static func makeSnapshot(
        deviceID: String = "device-1",
        deviceLabel: String = "Studio",
        files: [SettingsMemoryV2FileItem]
    ) -> SettingsMemoryV2Snapshot {
        SettingsMemoryV2Snapshot(
            deviceID: deviceID,
            deviceLabel: deviceLabel,
            memoryEnabled: true,
            hasGitDir: false,
            syncedDeviceCount: 1,
            totalDeviceCount: 1,
            episodicRetention: "90d",
            dreamEnabled: true,
            dreamRequireL1Approval: true,
            dreamLeaderDevice: deviceLabel,
            isDreamLeader: true,
            dreamLastRunAt: nil,
            dreamPendingSessions: 0,
            dreamStage: nil,
            semantic: .init(enabled: false, state: .disabled, modelLabel: "", downloadPercent: nil, indexedSections: 0, ramBytes: 0, error: nil),
            sync: .init(enabled: false, pendingRemovals: 0, peers: []),
            storage: .init(filesBytes: 128, historyBytes: 0, searchIndexBytes: 0, syncQueueBytes: 0, quotaBytes: 4096),
            externalSources: .ready([]),
            files: files,
            historyRuns: [],
            bots: [],
            botConfigurationAvailable: false,
            effectivePromptSlots: []
        )
    }

    /// P2: MemoryV2Screen.tsx:717-744 clears and reloads historyFile whenever selected path or updatedAt changes.
    @Test func selectedFileHistoryClearsAndReloadsWhenTimestampOrPathChanges() async {
        let v1Base = SettingsMemoryV2FileItem(
            path: "USER.md", title: "USER.md", group: .core, bytes: 10,
            updatedAt: "2026-12-01T00:00:00Z", synced: true, contentLoaded: false
        )
        let v2Base = SettingsMemoryV2FileItem(
            path: "USER.md", title: "USER.md", group: .core, bytes: 12,
            updatedAt: "2026-12-02T00:00:00Z", synced: true, contentLoaded: false
        )
        let v3Base = SettingsMemoryV2FileItem(
            path: "USER.md", title: "USER.md", group: .core, bytes: 14,
            updatedAt: "2026-12-03T00:00:00Z", synced: true, contentLoaded: false
        )
        let notesBase = SettingsMemoryV2FileItem(
            path: "NOTES.md", title: "NOTES.md", group: .other, bytes: 8,
            updatedAt: "2026-12-03T00:00:00Z", synced: true, contentLoaded: false
        )

        var loadCalls: [String] = []
        var userFactVersion = 0
        let actions = SettingsMemoryV2Actions(onLoadFileHistory: { path in
            loadCalls.append(path)
            if path == "USER.md" {
                userFactVersion += 1
                let ts = userFactVersion == 1 ? v1Base.updatedAt : v2Base.updatedAt
                return SettingsMemoryV2FileItem(
                    path: "USER.md", title: "USER.md", group: .core, bytes: 12,
                    updatedAt: ts, synced: true, currentFacts: ["Fact v\(userFactVersion)"],
                    historyEntries: [], historyVersionCount: userFactVersion, contentLoaded: true
                )
            }
            return SettingsMemoryV2FileItem(
                path: "NOTES.md", title: "NOTES.md", group: .other, bytes: 8,
                updatedAt: notesBase.updatedAt, synced: true, currentFacts: ["Notes fact"],
                historyEntries: [], historyVersionCount: 1, contentLoaded: true
            )
        })

        let vm = SettingsMemoryV2ViewModel(
            environmentID: "env-1",
            deviceLabel: "Studio",
            snapshot: Self.makeSnapshot(files: [v1Base, notesBase]),
            actions: actions,
            online: true
        )

        await vm.loadSelectedFileHistory()
        #expect(loadCalls == ["USER.md"])
        #expect(vm.selectedFile?.currentFacts == ["Fact v1"])
        #expect(vm.selectedFile?.updatedAt == v1Base.updatedAt)

        // Same path, newer updatedAt -> must clear stale v1 historyFile and reload v2.
        await vm.applyUpdate(
            snapshot: Self.makeSnapshot(files: [v2Base, notesBase]),
            deviceLabel: "Studio",
            online: true,
            actions: actions,
            dreamConsent: nil,
            settingsAccess: .init()
        )
        #expect(loadCalls == ["USER.md", "USER.md"])
        #expect(vm.selectedFile?.currentFacts == ["Fact v2"])
        #expect(vm.selectedFile?.updatedAt == v2Base.updatedAt)

        // Newer updatedAt with no loader (e.g. offline) -> must NOT keep preferring stale v2 historyFile by path.
        await vm.applyUpdate(
            snapshot: Self.makeSnapshot(files: [v3Base, notesBase]),
            deviceLabel: "Studio",
            online: false,
            actions: SettingsMemoryV2Actions(),
            dreamConsent: nil,
            settingsAccess: .init()
        )
        #expect(vm.selectedFile?.updatedAt == v3Base.updatedAt)
        #expect(vm.selectedFile?.contentLoaded == false)
        #expect(vm.selectedFile?.currentFacts.isEmpty == true)

        // Removal of USER.md falls through to NOTES.md -> loads NOTES.md history.
        await vm.applyUpdate(
            snapshot: Self.makeSnapshot(files: [notesBase]),
            deviceLabel: "Studio",
            online: true,
            actions: actions,
            dreamConsent: nil,
            settingsAccess: .init()
        )
        #expect(vm.selectedFile?.path == "NOTES.md")
        #expect(vm.selectedFile?.currentFacts == ["Notes fact"])
        #expect(loadCalls == ["USER.md", "USER.md", "NOTES.md"])
    }

    /// P1-3: SettingsMemoryRouteScreen.tsx:345-368 publishes the first memory snapshot independently
    /// of dream providers and the settings stream; a silent settings stream must still show the memory.
    @Test func silentSettingsStreamStillPublishesFirstMemorySnapshot() async throws {
        let client = ControlledMemoryTestClient()
        client.silentSettingsStream = true
        client.stallDreamProviders = true
        let machine = SettingsMachineRecord(id: "goat2-env", label: "Studio", status: .online)
        client.accessSnapshotOverride[machine.id] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true
        )
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": machine.id], machines: [machine], client: client)
        defer { route.stop() }

        var loadFinished = false
        let loadTask = Task { @MainActor in
            await route.load()
            loadFinished = true
        }
        let loadDeadline = ContinuousClock.now.advanced(by: .milliseconds(500))
        while !loadFinished && ContinuousClock.now < loadDeadline {
            // discipline-allow: test-fixed-sleep Bounds in-process hang check on a silent settings stream; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        let completed = loadFinished
        loadTask.cancel()

        #expect(completed, "load() must not block waiting for a silent settings stream or slow dream providers")
        #expect(route.state == .connected)
        #expect(route.showsTabs == true)
        #expect(route.v2.snapshot != nil)
        #expect(route.v2.snapshot?.files.first?.path == "USER.md")
        #expect(route.v2.settingsAccess.unavailableReason == "Loading memory settings from Studio…")

        // When settings later emit, Configure becomes writable without blocking the earlier snapshot.
        client.emitSettings(GoatCoreMemorySettingsState(
            state: "writable",
            settings: GoatCoreMemorySettings(
                memoryEnabled: true, episodicRetention: "30d", dreamEnabled: true,
                dreamRequireL1Approval: false, dreamAuthorizedProviders: ["codex"]
            )
        ))
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while route.v2.settingsAccess.unavailableReason != nil && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of an in-process stream; no child process is started.
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(route.v2.settingsAccess.unavailableReason == nil)
        #expect(route.v2.retention == "30d")
    }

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
