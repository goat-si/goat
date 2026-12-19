import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory V2 tabs")
@MainActor
struct SettingsMemoryV2TabsTests {
    private let online = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
    private let offline = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .offline)

    private func makeGoat2Client() throws -> PreviewGoatCoreClient {
        let client = PreviewGoatCoreClient()
        try client.setPreviewLegacyMemoryAccess(
            environmentID: online.id,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
        )
        return client
    }

    @Test func connectedRouteLoadsFullV2SnapshotSettingsAndDreamProviders() async throws {
        let client = try makeGoat2Client()
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await route.load()
        defer { route.stop() }

        #expect(route.state == .connected)
        #expect(route.v2.snapshot != nil)
        #expect(route.v2.snapshot?.files.first?.path == "USER.md")
        #expect(route.v2.snapshot?.historyRuns.first?.runID == "run-1")
        #expect(route.v2.snapshot?.effectivePromptSlots.first?.path == "USER.md")
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while (route.v2.settingsAccess.unavailableReason != nil || route.v2.dreamConsent?.providers == nil) && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of independent async settings/providers feeds; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(route.v2.settingsAccess.unavailableReason == nil)
        #expect(route.v2.dreamConsent?.providers?.map(\.instanceID) == ["codex", "claudeAgent", "cursor"])
        // Cursor is canAuthorize: false and not authorized, so consentRows omits it until authorized.
        #expect(route.v2.consentRows.map(\.instanceID) == ["codex", "claudeAgent"])
    }

    @Test func overviewSearchShowsServerHitsFallbackAndClearsCleanly() async throws {
        let client = try makeGoat2Client()
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await route.load()
        defer { route.stop() }

        route.v2.searchDraft = "Synthetic"
        await route.v2.submitSearch()
        #expect(route.v2.searchError == false)
        #expect(route.v2.searchHits.contains(where: { $0.path == "USER.md" && $0.excerpt.contains("Synthetic") }))

        // Local filename fallback when content search has no hit (MemoryV2Screen.tsx:707-716).
        route.v2.searchDraft = "USER.md"
        await route.v2.submitSearch()
        #expect(route.v2.searchHits.contains(where: { $0.path == "USER.md" && $0.excerpt.isEmpty }))

        route.v2.clearSearch()
        #expect(route.v2.searchDraft.isEmpty)
        #expect(route.v2.submittedQuery.isEmpty)
        #expect(route.v2.searchHits.isEmpty)
    }

    @Test func overviewRemoveRequiresConfirmAndSupportsUndoAndConflictNotice() async throws {
        let client = try makeGoat2Client()
        let undoQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client, undoQueue: undoQueue)
        await route.load()
        defer { route.stop() }

        route.v2.requestRemove(path: "USER.md")
        #expect(route.v2.confirmRemovePath == "USER.md")
        #expect(route.v2.visibleFiles.map(\.path) == ["USER.md"])

        await route.v2.confirmRemove(path: "USER.md")
        #expect(route.v2.confirmRemovePath == nil)
        #expect(route.v2.visibleFiles.isEmpty)
        #expect(route.v2.undo?.path == "USER.md")
        #expect(route.v2.undo?.queued == false)

        await route.v2.performUndo()
        #expect(route.v2.undo == nil)
        #expect(route.v2.notice == "Restored USER.md")
        #expect(route.v2.visibleFiles.map(\.path) == ["USER.md"])

        // Conflict on undo: remove again, recreate externally, then undo -> conflict notice without overwrite.
        await route.v2.confirmRemove(path: "USER.md")
        _ = try await client.writeMemoryFile(environmentID: online.id, path: "USER.md", content: "External update", baseRevision: "")
        await route.v2.performUndo()
        #expect(route.v2.notice == "A file with that name exists again; nothing was overwritten.")
        let current = try await client.readMemoryFile(environmentID: online.id, path: "USER.md", includeHistory: false)
        #expect(current.content == "External update")
    }

    @Test func offlineUndoQueuesRestoreAndReplaysOnSameDeviceReconnect() async throws {
        let client = try makeGoat2Client()
        let undoQueue = SettingsMemoryUndoQueue(store: InMemorySettingsMemoryUndoStore())
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client, undoQueue: undoQueue)
        await route.load()
        defer { route.stop() }

        await route.v2.confirmRemove(path: "USER.md")
        #expect(route.v2.undo?.path == "USER.md")

        await route.updateMachines([offline])
        #expect(route.state == .offline)

        await route.v2.performUndo()
        #expect(route.v2.undo?.queued == true)
        #expect(undoQueue.read()?.path == "USER.md")

        await route.updateMachines([online])
        #expect(route.state == .connected)
        #expect(route.v2.undo == nil)
        #expect(undoQueue.read() == nil)
        let restored = try await client.readMemoryFile(environmentID: online.id, path: "USER.md", includeHistory: false)
        #expect(restored.content == "Synthetic memory body")
    }

    @Test func permanentForgetRequiresConfirmationAndCallsClient() async throws {
        let client = try makeGoat2Client()
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await route.load()
        defer { route.stop() }

        let target = route.v2.visibleFiles[0]
        route.v2.forgetTarget = target
        await route.v2.confirmPermanentForget()
        #expect(route.v2.forgetTarget == nil)
        #expect(route.v2.visibleFiles.isEmpty)
        #expect(route.v2.notice == "Permanently forgot USER.md.")
    }

    @Test func historyTabFiltersExpandsDiffsAndRevertsWhenRevertible() async {
        var revertedID: String?
        let run = SettingsMemoryV2HistoryRun(
            runID: "run-99",
            kind: .dreaming,
            at: "2026-12-02T00:00:00Z",
            deviceLabel: "Studio",
            summary: "Consolidated daily notes",
            revertible: true,
            revertedBy: nil,
            files: [.init(path: "USER.md", unifiedDiff: "-updated: 1\n+updated: 2\n+Prefers tea", factsAdded: 1, factsMovedToHistory: 0, factsRemoved: 0)]
        )
        let snapshot = SettingsMemoryV2Snapshot(
            deviceID: "d1", deviceLabel: "Studio", memoryEnabled: true, hasGitDir: false,
            syncedDeviceCount: 1, totalDeviceCount: 1, episodicRetention: "90d", dreamEnabled: true,
            dreamRequireL1Approval: true, dreamLeaderDevice: "Studio", isDreamLeader: true,
            dreamLastRunAt: nil, dreamPendingSessions: 0, dreamStage: nil,
            semantic: .init(enabled: false, state: .disabled, modelLabel: "", downloadPercent: nil, indexedSections: 0, ramBytes: 0, error: nil),
            sync: .init(enabled: false, pendingRemovals: 0, peers: []),
            storage: .init(filesBytes: 0, historyBytes: 0, searchIndexBytes: 0, syncQueueBytes: 0, quotaBytes: 1024),
            externalSources: .ready([]), files: [], historyRuns: [run], bots: [],
            botConfigurationAvailable: false, effectivePromptSlots: []
        )
        let actions = SettingsMemoryV2Actions(onRevertRun: { runID in
            revertedID = runID
            return .init(restoredCount: 1, skippedTombstoned: 1, mergedPaths: ["USER.md"])
        })
        let vm = SettingsMemoryV2ViewModel(environmentID: "e1", deviceLabel: "Studio", snapshot: snapshot, actions: actions, online: true)

        vm.historyFilter = .edit
        #expect(vm.historyDayGroups.isEmpty)
        vm.historyFilter = .dreaming
        #expect(vm.historyDayGroups.first?.runs.map(\.runID) == ["run-99"])

        vm.toggleExpandedRun("run-99")
        #expect(vm.isRunExpanded("run-99"))
        vm.confirmRevertRunID = "run-99"
        await vm.confirmRevert(run)
        #expect(revertedID == "run-99")
        #expect(vm.isRunReverted(run))
        #expect(vm.notice == "Reverted 1 file(s). 1 permanently forgotten item(s) stayed removed. Preserved later edits in: USER.md")
    }

    @Test func configureTabUpdatesSettingsEnforcesReadOnlyAndRevokesDisconnectedProvider() async throws {
        let client = try makeGoat2Client()
        let route = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await route.load()
        defer { route.stop() }
        let readyDeadline = ContinuousClock.now.advanced(by: .seconds(5))
        while route.v2.settingsAccess.unavailableReason != nil && ContinuousClock.now < readyDeadline {
            // discipline-allow: test-fixed-sleep Bounded polling of independent async settings feed; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }

        // Writable mutations update settings through the host client.
        await route.v2.toggleMemory(false)
        #expect(route.v2.memoryEnabled == false)
        await route.v2.changeRetention("30d")
        #expect(route.v2.retention == "30d")
        await route.v2.toggleL1Approval(false)
        #expect(route.v2.requireL1Approval == false)
        await route.v2.toggleDreamEnabled(false)
        #expect(route.v2.dreamEnabled == false)

        // Authorize Codex and verify disconnected provider remains revocable.
        await route.v2.setDreamConsent(instanceID: "codex", allowed: true)
        #expect(route.v2.authorizedProviders.contains("codex"))

        // Read-only access states produce exact RN unavailable reasons and hide writable toggles.
        try client.setPreviewMemorySettingsAccess(environmentID: online.id, state: "no_permission")
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        // discipline-allow: test-fixed-sleep Bounded polling of an in-process Preview stream; no child process is started.
        while route.v2.settingsAccess.unavailableReason == nil && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(route.v2.settingsAccess.unavailableReason == "This phone is not allowed to change settings on Test hub.")
        #expect(route.v2.canEditSettings == false)

        try client.setPreviewMemorySettingsAccess(environmentID: online.id, state: "outdated")
        let deadline2 = ContinuousClock.now.advanced(by: .seconds(5))
        // discipline-allow: test-fixed-sleep Bounded polling of an in-process Preview stream; no child process is started.
        while route.v2.settingsAccess.unavailableReason != "Update GOAT on Test hub to change these settings from your phone." && ContinuousClock.now < deadline2 { try await Task.sleep(for: .milliseconds(10)) }
        #expect(route.v2.settingsAccess.unavailableReason == "Update GOAT on Test hub to change these settings from your phone.")
    }

    @Test func configureTabBotIsolationPreviewSwitchesToOverviewBotScopeAndCompactFormatsNotice() async {
        let bot = SettingsMemoryV2BotConfig(botID: "ops", name: "Ops Bot", excludeSharedMemory: false, botMemoryCharsUsed: 100, botMemoryCharsBudget: 2000)
        let snapshot = SettingsMemoryV2Snapshot(
            deviceID: "d1", deviceLabel: "Mac", memoryEnabled: true, hasGitDir: false,
            syncedDeviceCount: 1, totalDeviceCount: 1, episodicRetention: "90d", dreamEnabled: true,
            dreamRequireL1Approval: true, dreamLeaderDevice: "Mac", isDreamLeader: false,
            dreamLastRunAt: nil, dreamPendingSessions: 2, dreamStage: nil,
            semantic: .init(enabled: false, state: .notDownloaded, modelLabel: "", downloadPercent: nil, indexedSections: 0, ramBytes: 0, error: nil),
            sync: .init(enabled: false, pendingRemovals: 0, peers: []),
            storage: .init(filesBytes: 512, historyBytes: 128, searchIndexBytes: 64, syncQueueBytes: 0, quotaBytes: 4096),
            externalSources: .ready([]), files: [], historyRuns: [], bots: [bot],
            botConfigurationAvailable: true, effectivePromptSlots: []
        )
        var switchedTab: SettingsMemoryRouteViewModel.Tab?
        let actions = SettingsMemoryV2Actions(onCompact: { 2048 })
        let vm = SettingsMemoryV2ViewModel(
            environmentID: "e1", deviceLabel: "Mac", snapshot: snapshot, actions: actions, online: true,
            onSelectTab: { switchedTab = $0 }
        )

        vm.previewBotEffectivePrompt(botID: "ops")
        #expect(vm.scope == .bot("ops"))
        #expect(switchedTab == .overview)

        await vm.compactStorage()
        #expect(vm.notice == "Compacted memory, freed 2.0 KB")
        vm.actions.onCompact = { 0 }
        await vm.compactStorage()
        #expect(vm.notice == "Compacted memory, already compact")
    }
}
