import Foundation

public struct SettingsMemoryV2RevertFeedback: Equatable, Sendable {
    public let restoredCount: Int
    public let skippedTombstoned: Int
    public let mergedPaths: [String]
    public init(restoredCount: Int, skippedTombstoned: Int, mergedPaths: [String]) {
        self.restoredCount = restoredCount; self.skippedTombstoned = skippedTombstoned; self.mergedPaths = mergedPaths
    }
}

public struct SettingsMemoryV2DreamProviderItem: Identifiable, Equatable, Sendable {
    public var id: String { instanceID }
    public let instanceID: String
    public let name: String
    public let canAuthorize: Bool
    public init(instanceID: String, name: String, canAuthorize: Bool) {
        self.instanceID = instanceID; self.name = name; self.canAuthorize = canAuthorize
    }
}

public struct SettingsMemoryV2DreamConsent: Sendable {
    public let providers: [SettingsMemoryV2DreamProviderItem]?
    public let authorized: [String]
    public let onSetConsent: (@MainActor (String, Bool) async throws -> Void)?
    public init(
        providers: [SettingsMemoryV2DreamProviderItem]?,
        authorized: [String],
        onSetConsent: (@MainActor (String, Bool) async throws -> Void)? = nil
    ) {
        self.providers = providers; self.authorized = authorized; self.onSetConsent = onSetConsent
    }
}

public struct SettingsMemoryV2SettingsAccess: Equatable, Sendable {
    public let busy: Bool
    public let unavailableReason: String?
    public init(busy: Bool = false, unavailableReason: String? = nil) {
        self.busy = busy; self.unavailableReason = unavailableReason
    }
}

public enum SettingsMemoryV2UndoResult: Equatable, Sendable { case restored, conflict }

public struct SettingsMemoryV2SearchResponse: Equatable, Sendable {
    public let hits: [SettingsMemoryV2SearchHit]
    public let incomplete: Bool
    public init(hits: [SettingsMemoryV2SearchHit], incomplete: Bool) {
        self.hits = hits; self.incomplete = incomplete
    }
}

public struct SettingsMemoryV2Actions: Sendable {
    public var onToggleMemory: (@MainActor (Bool) async throws -> Void)?
    public var onChangeRetention: (@MainActor (String) async throws -> Void)?
    public var onToggleL1Approval: (@MainActor (Bool) async throws -> Void)?
    public var onToggleDreamEnabled: (@MainActor (Bool) async throws -> Void)?
    public var onDreamNow: (@MainActor () async throws -> Void)?
    public var onCancelDream: (@MainActor () async throws -> Void)?
    public var onToggleSemantic: (@MainActor (Bool) async throws -> Void)?
    public var onSemanticAction: (@MainActor (String) async throws -> Void)?
    public var onToggleSync: (@MainActor (Bool) async throws -> Void)?
    public var onSyncNow: (@MainActor () async throws -> Void)?
    public var onToggleBotExcludeShared: (@MainActor (String, Bool) async throws -> Void)?
    public var onResetBotMemory: (@MainActor (String) async throws -> Void)?
    public var onCompact: (@MainActor () async throws -> Int)?
    public var onRemoveFile: (@MainActor (String) async throws -> String)?
    public var onUndoRemove: (@MainActor (String, String) async throws -> SettingsMemoryV2UndoResult)?
    public var onPermanentForgetFile: (@MainActor (String) async throws -> Void)?
    public var onLoadFileHistory: (@MainActor (String) async throws -> SettingsMemoryV2FileItem)?
    public var onSearch: (@MainActor (String) async throws -> SettingsMemoryV2SearchResponse)?
    public var onRevertRun: (@MainActor (String) async throws -> SettingsMemoryV2RevertFeedback)?
    public var onReadFileText: SettingsMemoryFileEditorModel.Load?
    public var onSaveFileText: SettingsMemoryFileEditorModel.Save?

    public init(
        onToggleMemory: (@MainActor (Bool) async throws -> Void)? = nil,
        onChangeRetention: (@MainActor (String) async throws -> Void)? = nil,
        onToggleL1Approval: (@MainActor (Bool) async throws -> Void)? = nil,
        onToggleDreamEnabled: (@MainActor (Bool) async throws -> Void)? = nil,
        onDreamNow: (@MainActor () async throws -> Void)? = nil,
        onCancelDream: (@MainActor () async throws -> Void)? = nil,
        onToggleSemantic: (@MainActor (Bool) async throws -> Void)? = nil,
        onSemanticAction: (@MainActor (String) async throws -> Void)? = nil,
        onToggleSync: (@MainActor (Bool) async throws -> Void)? = nil,
        onSyncNow: (@MainActor () async throws -> Void)? = nil,
        onToggleBotExcludeShared: (@MainActor (String, Bool) async throws -> Void)? = nil,
        onResetBotMemory: (@MainActor (String) async throws -> Void)? = nil,
        onCompact: (@MainActor () async throws -> Int)? = nil,
        onRemoveFile: (@MainActor (String) async throws -> String)? = nil,
        onUndoRemove: (@MainActor (String, String) async throws -> SettingsMemoryV2UndoResult)? = nil,
        onPermanentForgetFile: (@MainActor (String) async throws -> Void)? = nil,
        onLoadFileHistory: (@MainActor (String) async throws -> SettingsMemoryV2FileItem)? = nil,
        onSearch: (@MainActor (String) async throws -> SettingsMemoryV2SearchResponse)? = nil,
        onRevertRun: (@MainActor (String) async throws -> SettingsMemoryV2RevertFeedback)? = nil
    ) {
        self.onToggleMemory = onToggleMemory; self.onChangeRetention = onChangeRetention
        self.onToggleL1Approval = onToggleL1Approval; self.onToggleDreamEnabled = onToggleDreamEnabled
        self.onDreamNow = onDreamNow; self.onCancelDream = onCancelDream
        self.onToggleSemantic = onToggleSemantic; self.onSemanticAction = onSemanticAction
        self.onToggleSync = onToggleSync; self.onSyncNow = onSyncNow
        self.onToggleBotExcludeShared = onToggleBotExcludeShared; self.onResetBotMemory = onResetBotMemory
        self.onCompact = onCompact; self.onRemoveFile = onRemoveFile
        self.onUndoRemove = onUndoRemove; self.onPermanentForgetFile = onPermanentForgetFile
        self.onLoadFileHistory = onLoadFileHistory; self.onSearch = onSearch; self.onRevertRun = onRevertRun
    }
}

/// Converts GOAT 2 host wire models into MemoryV2Snapshot (apps/mobile/src/features/settings/Goat2Memory.ts:35-203).
public enum SettingsMemoryV2Builder {
    public static func toFileItem(
        _ entry: GoatCoreMemoryFileEntry,
        document: GoatCoreMemoryFileDocument? = nil,
        includeHistory: Bool = false
    ) -> SettingsMemoryV2FileItem {
        let parts = entry.path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        let botID = parts.first == "bots" && parts.count > 1 ? parts[1] : nil
        let groupRaw = SettingsMemoryFormatting.group(path: entry.path, kind: entry.kind, hasConflict: entry.hasConflict)
        let group = SettingsMemoryV2FileGroup(rawValue: groupRaw) ?? .other
        let entityKind: String? = entry.entityKind ?? (entry.kind == "people" ? "person" : (entry.kind == "company" ? "org" : nil))
        let historyLines = includeHistory ? (document?.history ?? []).flatMap { SettingsMemoryFormatting.contentLines($0.content) } : []
        return SettingsMemoryV2FileItem(
            path: entry.path,
            title: parts.last ?? entry.path,
            group: group,
            botID: botID,
            entityKind: entityKind,
            bytes: document?.bytes ?? entry.bytes,
            updatedAt: document?.updatedAt ?? entry.updatedAt,
            synced: document?.synced ?? entry.synced,
            hasConflict: entry.hasConflict || !(document?.conflicts.isEmpty ?? true),
            filingOnly: entry.path == "TAXONOMY.md",
            currentFacts: document.map { SettingsMemoryFormatting.contentLines($0.content) } ?? [],
            historyEntries: historyLines,
            historyVersionCount: includeHistory ? (document?.history?.count ?? 0) : 0,
            contentLoaded: document != nil,
            kind: entry.kind
        )
    }

    public static func withHistory(
        _ file: SettingsMemoryV2FileItem,
        document: GoatCoreMemoryFileDocument
    ) -> SettingsMemoryV2FileItem {
        SettingsMemoryV2FileItem(
            path: file.path, title: file.title, group: file.group, botID: file.botID, entityKind: file.entityKind,
            bytes: file.bytes, updatedAt: file.updatedAt, synced: file.synced, hasConflict: file.hasConflict,
            filingOnly: file.filingOnly,
            currentFacts: SettingsMemoryFormatting.contentLines(document.content),
            historyEntries: (document.history ?? []).flatMap { SettingsMemoryFormatting.contentLines($0.content) },
            historyVersionCount: document.history?.count ?? 0,
            contentLoaded: true,
            kind: file.kind
        )
    }

    public static func buildSnapshot(
        deviceLabel: String,
        status: GoatCoreMemoryLiveStatus,
        files: [GoatCoreMemoryFileEntry],
        historyRuns: [GoatCoreMemoryHistoryRun],
        prompt: GoatCoreMemoryEffectivePrompt,
        externalSources: GoatCoreMemoryExternalSources?
    ) -> SettingsMemoryV2Snapshot {
        let peers = status.sync.peers.map { peer in
            SettingsMemoryV2SyncPeer(
                deviceID: peer.deviceId,
                name: peer.name ?? peer.deviceId,
                connected: peer.state == "idle" || peer.state == "syncing" || peer.state == "caught_up",
                lastSyncAt: peer.lastSyncedAt
            )
        }
        let connectedPeers = peers.filter(\.connected).count
        let semanticState = SettingsMemoryV2SemanticState(rawValue: status.semantic?.state ?? "disabled") ?? .disabled
        let externalState: SettingsMemoryV2ExternalSourcesState = externalSources.map {
            .ready($0.sources.map {
                SettingsMemoryV2ExternalSourceItem(id: $0.id, label: $0.label, state: $0.state, fileCount: $0.fileCount, lastIndexedAt: $0.lastIndexedAt)
            })
        } ?? .error
        let mappedRuns = historyRuns.map { run in
            SettingsMemoryV2HistoryRun(
                runID: run.runId,
                kind: SettingsMemoryV2HistoryRunKind(rawValue: run.kind) ?? .edit,
                at: run.at,
                deviceLabel: run.actor.isEmpty ? run.deviceId : run.actor,
                summary: run.summary,
                // Goat2Memory.ts:105-106: Phone History is read-only even though desktop can revert these runs.
                revertible: false,
                revertedBy: run.revertedBy,
                files: run.files.map {
                    SettingsMemoryV2HistoryRunFileDiff(
                        path: $0.path, unifiedDiff: $0.unifiedDiff,
                        factsAdded: $0.factsAdded, factsMovedToHistory: $0.factsMovedToHistory, factsRemoved: $0.factsRemoved
                    )
                }
            )
        }
        return SettingsMemoryV2Snapshot(
            deviceID: status.deviceId, deviceLabel: deviceLabel, memoryEnabled: status.enabled,
            hasGitDir: status.hasGitDir ?? false,
            syncedDeviceCount: status.syncEnabled ? connectedPeers + 1 : 0,
            totalDeviceCount: peers.count + 1,
            episodicRetention: status.episodicRetention ?? "90d",
            dreamEnabled: status.dreamEnabled ?? false,
            dreamRequireL1Approval: status.dreamRequireL1Approval ?? false,
            dreamLeaderDevice: status.dreamLeaderDevice ?? "",
            isDreamLeader: status.dreamLeaderDevice == status.deviceId,
            dreamLastRunAt: status.dreamLastRunAt,
            dreamPendingSessions: status.dreamPendingSessions ?? 0,
            dreamStage: status.dreamStage.flatMap(SettingsMemoryV2DreamStage.init(rawValue:)),
            semantic: SettingsMemoryV2Semantic(
                enabled: status.semantic?.enabled ?? false, state: semanticState, modelLabel: "",
                downloadPercent: status.semantic?.downloadPercent,
                indexedSections: status.semantic?.indexedChunks ?? 0,
                ramBytes: status.semantic?.ramBytes ?? 0,
                error: status.semantic?.error ?? status.indexError
            ),
            sync: SettingsMemoryV2Sync(enabled: status.syncEnabled, pendingRemovals: status.tombstoneCount, peers: peers),
            storage: SettingsMemoryV2StorageBreakdown(
                filesBytes: status.budget.filesBytes, historyBytes: status.budget.historyBytes,
                searchIndexBytes: status.budget.indexBytes,
                syncQueueBytes: status.budget.syncJournalBytes + status.budget.inboxBytes,
                quotaBytes: max(status.budget.filesHardBytes, status.budget.syncJournalHardBytes, 16 * 1024 * 1024)
            ),
            externalSources: externalState,
            files: files.map { toFileItem($0) },
            historyRuns: mappedRuns,
            bots: [],
            botConfigurationAvailable: false,
            effectivePromptSlots: prompt.slots.map {
                SettingsMemoryV2PromptSlot(
                    slot: $0.slot, path: $0.path, charsUsed: $0.charsUsed, charsBudget: $0.charsBudget,
                    truncatedChars: $0.truncatedChars, included: $0.included, reason: $0.reason
                )
            }
        )
    }
}
