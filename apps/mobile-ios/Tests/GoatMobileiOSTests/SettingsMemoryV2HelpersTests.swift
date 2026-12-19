import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory V2 helpers")
struct SettingsMemoryV2HelpersTests {
    @Test func formatMemoryBytesMatchesRNBoundaries() {
        // MemoryV2Screen.tsx:270-277
        #expect(SettingsMemoryV2Helpers.formatBytes(0) == "0 B")
        #expect(SettingsMemoryV2Helpers.formatBytes(-5) == "0 B")
        #expect(SettingsMemoryV2Helpers.formatBytes(512) == "512 B")
        #expect(SettingsMemoryV2Helpers.formatBytes(1024) == "1.0 KB")
        #expect(SettingsMemoryV2Helpers.formatBytes(1536) == "1.5 KB")
        #expect(SettingsMemoryV2Helpers.formatBytes(10 * 1024) == "10 KB")
        #expect(SettingsMemoryV2Helpers.formatBytes(1024 * 1024) == "1.0 MB")
        #expect(SettingsMemoryV2Helpers.formatBytes(12 * 1024 * 1024) == "12 MB")
    }

    @Test func formatMemoryDateLabelHandlesNilInvalidAndISO8601() {
        // MemoryV2Screen.tsx:279-289
        #expect(SettingsMemoryV2Helpers.formatDateLabel(nil) == "Never")
        #expect(SettingsMemoryV2Helpers.formatDateLabel("not-a-date") == "not-a-date")
        let formatted = SettingsMemoryV2Helpers.formatDateLabel("2026-10-15T12:30:00.000Z", locale: Locale(identifier: "en_US"))
        #expect(formatted != "2026-10-15T12:30:00.000Z")
        #expect(!formatted.isEmpty)
    }

    @Test func groupMemoryV2FilesOrdersGroupsAndAppliesScopes() {
        // MemoryV2Screen.tsx:237-245, 291-316, 642-646
        let files = [
            SettingsMemoryV2FileItem(path: "threads/t1.md", title: "t1.md", group: .threads, bytes: 10, updatedAt: "2026-10-15T00:00:00Z", synced: false),
            SettingsMemoryV2FileItem(path: "bots/ops/MEMORY.md", title: "MEMORY.md", group: .bots, botID: "ops", bytes: 20, updatedAt: "2026-10-15T00:00:00Z", synced: true),
            SettingsMemoryV2FileItem(path: "USER.md", title: "USER.md", group: .core, bytes: 30, updatedAt: "2026-10-15T00:00:00Z", synced: true),
            SettingsMemoryV2FileItem(path: "people/ada.md", title: "ada.md", group: .people, entityKind: "person", bytes: 40, updatedAt: "2026-10-15T00:00:00Z", synced: true),
            SettingsMemoryV2FileItem(path: "projects/goat.md", title: "goat.md", group: .projects, bytes: 50, updatedAt: "2026-10-15T00:00:00Z", synced: true),
        ]

        let all = SettingsMemoryV2Helpers.groupFiles(files, scope: .all)
        #expect(all.map(\.group) == [.core, .people, .projects, .bots, .threads])
        #expect(all.map(\.label) == ["Me", "People & Orgs", "Work & Projects", "Bots", "Threads"])

        let shared = SettingsMemoryV2Helpers.groupFiles(files, scope: .shared)
        #expect(shared.map(\.group) == [.core, .people, .projects])

        let bot = SettingsMemoryV2Helpers.groupFiles(files, scope: .bot("ops"))
        #expect(bot.map(\.group) == [.bots])
        #expect(bot.first?.files.map(\.path) == ["bots/ops/MEMORY.md"])
    }

    @Test func parseAccessibleDiffLinesHidesAndRevealsUpdatedMetadata() {
        // MemoryV2Screen.tsx:318-335
        let diff = """
        --- a/USER.md
        +++ b/USER.md
        @@ -1,3 +1,3 @@
        -updated: 2026-10-14T00:00:00Z
        +updated: 2026-10-15T00:00:00Z
         Prefers SwiftUI
        -Old fact
        +New fact
        """

        let hidden = SettingsMemoryV2Helpers.parseAccessibleDiffLines(diff, showMeta: false)
        #expect(hidden.hiddenMetaCount == 2)
        #expect(hidden.lines == [
            .init(kind: .context, text: "Prefers SwiftUI"),
            .init(kind: .remove, text: "Old fact"),
            .init(kind: .add, text: "New fact"),
        ])

        let shown = SettingsMemoryV2Helpers.parseAccessibleDiffLines(diff, showMeta: true)
        #expect(shown.hiddenMetaCount == 0)
        #expect(shown.lines.count == 5)
    }

    @Test func groupHistoryRunsByDayFiltersAndPreservesOrder() {
        // MemoryV2Screen.tsx:337-353
        let runs = [
            SettingsMemoryV2HistoryRun(runID: "r1", kind: .dreaming, at: "2026-12-02T10:00:00Z", deviceLabel: "Mac", summary: "Dream 1", revertible: false, revertedBy: nil, files: []),
            SettingsMemoryV2HistoryRun(runID: "r2", kind: .edit, at: "2026-12-02T09:00:00Z", deviceLabel: "Phone", summary: "Edit 1", revertible: false, revertedBy: nil, files: []),
            SettingsMemoryV2HistoryRun(runID: "r3", kind: .edit, at: "2026-12-01T08:00:00Z", deviceLabel: "Phone", summary: "Edit 2", revertible: false, revertedBy: nil, files: []),
        ]

        let all = SettingsMemoryV2Helpers.groupHistoryRunsByDay(runs, filter: .all, locale: Locale(identifier: "en_US"))
        #expect(all.count == 2)
        #expect(all[0].runs.map(\.runID) == ["r1", "r2"])
        #expect(all[1].runs.map(\.runID) == ["r3"])

        let edits = SettingsMemoryV2Helpers.groupHistoryRunsByDay(runs, filter: .edit, locale: Locale(identifier: "en_US"))
        #expect(edits.flatMap(\.runs).map(\.runID) == ["r2", "r3"])
    }

    @Test func formatSemanticStateLabelsAvoidForbiddenJargon() {
        // MemoryV2Screen.tsx:235, 355-365
        let cases: [(SettingsMemoryV2SemanticState, Double?, Int, String?, String)] = [
            (.disabled, nil, 0, nil, "Disabled (keyword search active)"),
            (.notDownloaded, nil, 0, nil, "Not downloaded (keyword fallback)"),
            (.downloading, 42, 0, nil, "Downloading 42%"),
            (.downloading, nil, 0, nil, "Downloading model..."),
            (.readyWarm, nil, 2 * 1024 * 1024, nil, "Ready (Warm, 2.0 MB)"),
            (.readyUnloaded, nil, 0, nil, "Ready (Idle, loads on demand)"),
            (.fallbackFtsOnly, nil, 0, nil, "Keyword fallback active"),
            (.error, nil, 0, "disk full", "Error: disk full"),
            (.error, nil, 0, nil, "Download error"),
        ]
        for (state, percent, ram, error, expected) in cases {
            let semantic = SettingsMemoryV2Semantic(enabled: true, state: state, modelLabel: "", downloadPercent: percent, indexedSections: 0, ramBytes: ram, error: error)
            let label = SettingsMemoryV2Helpers.formatSemanticStateLabel(semantic)
            #expect(label == expected)
            #expect(!SettingsMemoryV2Helpers.containsForbiddenJargon(label))
        }
    }

    @Test func resolveEffectivePromptSlotsAppliesBotExclusionAndReasonLabels() {
        // MemoryV2Screen.tsx:405-418, 674-684
        let snapshot = SettingsMemoryV2Snapshot(
            deviceID: "d1",
            deviceLabel: "Mac",
            memoryEnabled: true,
            hasGitDir: false,
            syncedDeviceCount: 1,
            totalDeviceCount: 1,
            episodicRetention: "90d",
            dreamEnabled: true,
            dreamRequireL1Approval: true,
            dreamLeaderDevice: "Mac",
            isDreamLeader: true,
            dreamLastRunAt: nil,
            dreamPendingSessions: 0,
            dreamStage: nil,
            semantic: .init(enabled: false, state: .disabled, modelLabel: "", downloadPercent: nil, indexedSections: 0, ramBytes: 0, error: nil),
            sync: .init(enabled: false, pendingRemovals: 0, peers: []),
            storage: .init(filesBytes: 0, historyBytes: 0, searchIndexBytes: 0, syncQueueBytes: 0, quotaBytes: 64 * 1024 * 1024),
            externalSources: .ready([]),
            files: [],
            historyRuns: [],
            bots: [.init(botID: "ops", name: "Ops", excludeSharedMemory: true, botMemoryCharsUsed: 320, botMemoryCharsBudget: 2000)],
            botConfigurationAvailable: true,
            effectivePromptSlots: [
                .init(slot: "User Profile", path: "USER.md", charsUsed: 120, charsBudget: 2000, truncatedChars: 0, included: true, reason: nil),
                .init(slot: "Global Operating Rules", path: "MEMORY.md", charsUsed: 200, charsBudget: 2500, truncatedChars: 0, included: true, reason: nil),
                .init(slot: "Bot Memory", path: "bots/<botId>/MEMORY.md", charsUsed: 0, charsBudget: 2000, truncatedChars: 0, included: false, reason: "Loaded only on bot threads for the active bot."),
            ]
        )

        let slots = SettingsMemoryV2Helpers.resolveEffectivePromptSlots(snapshot, scope: .bot("ops"))
        #expect(slots[0].included == false)
        #expect(slots[0].reason == "Shared account memory excluded for this bot.")
        #expect(slots[1].included == false)
        #expect(slots[2].included == true)
        #expect(slots[2].path == "bots/ops/MEMORY.md")
        #expect(slots[2].charsUsed == 320)

        #expect(SettingsMemoryV2Helpers.promptReasonLabel("missing") == "Not loaded")
        #expect(SettingsMemoryV2Helpers.promptReasonLabel("empty") == "Empty")
        #expect(SettingsMemoryV2Helpers.promptReasonLabel("unverified") == "Not verified")
        #expect(SettingsMemoryV2Helpers.promptReasonLabel("read_error") == "Could not read this file")
        #expect(SettingsMemoryV2Helpers.promptReasonLabel("excluded_shared_memory") == "Shared account memory is excluded for this bot.")
    }

    @Test func builderMapsGoat2StatusFilesHistoryPromptAndExternalSources() {
        // Goat2Memory.ts:59-203
        let status = GoatCoreMemoryLiveStatus(
            enabled: true, syncEnabled: true, deviceId: "dev-1", tombstoneCount: 3, indexError: nil,
            budget: .init(filesBytes: 120, filesHardBytes: 2048, historyBytes: 64, indexBytes: 32, syncJournalBytes: 16, syncJournalHardBytes: 256, inboxBytes: 8),
            sync: .init(peers: [.init(deviceId: "dev-2", name: "Studio", state: "caught_up", lastSyncedAt: "2026-10-15T00:00:00Z")]),
            semantic: .init(enabled: true, state: "ready_warm", downloadPercent: nil, indexedChunks: 42, ramBytes: 1024, error: nil),
            episodicRetention: "30d", dreamEnabled: true, dreamRequireL1Approval: false,
            dreamLeaderDevice: "dev-1", dreamPendingSessions: 4, dreamLastRunAt: "2026-10-15T00:00:00Z", dreamStage: "gate", hasGitDir: true
        )
        let entries = [
            GoatCoreMemoryFileEntry(path: "TAXONOMY.md", kind: "other", bytes: 50, revision: "r1", updatedAt: "2026-10-15T00:00:00Z", synced: true, virtualMerged: false, hasConflict: false),
            GoatCoreMemoryFileEntry(path: "people/sam.md", kind: "people", bytes: 80, revision: "r2", updatedAt: "2026-10-15T00:00:00Z", synced: false, virtualMerged: false, hasConflict: false),
            GoatCoreMemoryFileEntry(path: "bots/ops-bot/MEMORY.md", kind: "bot", bytes: 90, revision: "r3", updatedAt: "2026-10-15T00:00:00Z", synced: true, virtualMerged: false, hasConflict: false),
        ]
        let runs = [
            GoatCoreMemoryHistoryRun(runId: "run-1", kind: "edit", at: "2026-12-02T00:00:00Z", actor: "ui", deviceId: "dev-1", summary: "Edited", revertible: true, revertedBy: nil, files: [])
        ]
        let prompt = GoatCoreMemoryEffectivePrompt(botId: nil, excludeSharedMemory: false, l1Hash: "h", slots: [], rendered: "")

        let snapshot = SettingsMemoryV2Builder.buildSnapshot(
            deviceLabel: "MacBook",
            status: status,
            files: entries,
            historyRuns: runs,
            prompt: prompt,
            externalSources: nil
        )

        #expect(snapshot.syncedDeviceCount == 2)
        #expect(snapshot.totalDeviceCount == 2)
        #expect(snapshot.isDreamLeader == true)
        #expect(snapshot.dreamStage == .gate)
        #expect(snapshot.hasGitDir == true)
        #expect(snapshot.storage.syncQueueBytes == 24)
        #expect(snapshot.storage.quotaBytes == 16 * 1024 * 1024)
        #expect(snapshot.externalSources == .error)
        #expect(snapshot.botConfigurationAvailable == false)
        // Phone History is read-only (Goat2Memory.ts:105-106).
        #expect(snapshot.historyRuns.first?.revertible == false)
        #expect(snapshot.files.first(where: { $0.path == "TAXONOMY.md" })?.filingOnly == true)
        #expect(snapshot.files.first(where: { $0.path == "people/sam.md" })?.entityKind == "person")
        #expect(snapshot.files.first(where: { $0.path == "bots/ops-bot/MEMORY.md" })?.botID == "ops-bot")
    }
}
