import Foundation

/// Scope filter for the Overview tab (MemoryV2Screen.tsx:24, 291-299).
public enum SettingsMemoryV2Scope: Equatable, Hashable, Sendable {
    case all
    case shared
    case bot(String)
}

/// File groups in Overview tab (MemoryV2Screen.tsx:28-30, 237-245).
public enum SettingsMemoryV2FileGroup: String, CaseIterable, Equatable, Hashable, Sendable {
    case core, people, projects, agent, tasks, episodic, external
    case concepts, sites, machines, bots, threads, conflicts, companies, other
}

/// History run kinds (MemoryV2Screen.tsx:31).
public enum SettingsMemoryV2HistoryRunKind: String, CaseIterable, Equatable, Hashable, Sendable {
    case dreaming, extraction, edit, remove, revert
}

/// History tab filter chips (MemoryV2Screen.tsx:252-258).
public enum SettingsMemoryV2HistoryFilter: String, CaseIterable, Identifiable, Equatable, Hashable, Sendable {
    case all, dreaming, extraction, edit, revert
    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .all: return GoatL10n.sourceText("All")
        case .dreaming: return GoatL10n.sourceText("Dreaming")
        case .extraction: return GoatL10n.sourceText("Extraction")
        case .edit: return GoatL10n.sourceText("Edits")
        case .revert: return GoatL10n.sourceText("Reverts")
        }
    }
}

/// Dreaming stages (MemoryV2Screen.tsx:32, 246-251).
public enum SettingsMemoryV2DreamStage: String, CaseIterable, Equatable, Hashable, Sendable {
    case collect, consolidate, gate, commit
    public var label: String {
        switch self {
        case .collect: return GoatL10n.sourceText("Collect")
        case .consolidate: return GoatL10n.sourceText("Consolidate")
        case .gate: return GoatL10n.sourceText("Gate")
        case .commit: return GoatL10n.sourceText("Commit")
        }
    }
}

/// Local semantic search states (MemoryV2Screen.tsx:26-27).
public enum SettingsMemoryV2SemanticState: String, Equatable, Hashable, Sendable {
    case disabled
    case notDownloaded = "not_downloaded"
    case downloading
    case readyWarm = "ready_warm"
    case readyUnloaded = "ready_unloaded"
    case fallbackFtsOnly = "fallback_fts_only"
    case error
}

public struct SettingsMemoryV2FileItem: Identifiable, Equatable, Sendable {
    public var id: String { path }
    public let path: String
    public let title: String
    public let group: SettingsMemoryV2FileGroup
    public let botID: String?
    public let entityKind: String?
    public let bytes: Int
    public let updatedAt: String
    public let synced: Bool
    public let hasConflict: Bool
    public let filingOnly: Bool
    public let currentFacts: [String]
    public let historyEntries: [String]
    public let historyVersionCount: Int
    public let contentLoaded: Bool
    /// The host's file kind; empty when it is not known.
    public let kind: String

    public init(
        path: String, title: String, group: SettingsMemoryV2FileGroup, botID: String? = nil,
        entityKind: String? = nil, bytes: Int, updatedAt: String, synced: Bool,
        hasConflict: Bool = false, filingOnly: Bool = false, currentFacts: [String] = [],
        historyEntries: [String] = [], historyVersionCount: Int = 0, contentLoaded: Bool = false, kind: String = ""
    ) {
        self.path = path; self.title = title; self.group = group; self.botID = botID; self.entityKind = entityKind
        self.bytes = bytes; self.updatedAt = updatedAt; self.synced = synced; self.hasConflict = hasConflict
        self.filingOnly = filingOnly; self.currentFacts = currentFacts; self.historyEntries = historyEntries
        self.historyVersionCount = historyVersionCount; self.contentLoaded = contentLoaded
        self.kind = kind
    }
}

public struct SettingsMemoryV2SearchHit: Equatable, Sendable {
    public let path: String
    public let line: Int?
    public let endLine: Int?
    public let excerpt: String

    public init(path: String, line: Int? = nil, endLine: Int? = nil, excerpt: String) {
        self.path = path; self.line = line; self.endLine = endLine; self.excerpt = excerpt
    }
}

public struct SettingsMemoryV2HistoryRunFileDiff: Identifiable, Equatable, Sendable {
    public var id: String { path }
    public let path: String
    public let unifiedDiff: String
    public let factsAdded: Int
    public let factsMovedToHistory: Int
    public let factsRemoved: Int

    public init(path: String, unifiedDiff: String, factsAdded: Int, factsMovedToHistory: Int, factsRemoved: Int) {
        self.path = path; self.unifiedDiff = unifiedDiff
        self.factsAdded = factsAdded; self.factsMovedToHistory = factsMovedToHistory; self.factsRemoved = factsRemoved
    }
}

public struct SettingsMemoryV2HistoryRun: Identifiable, Equatable, Sendable {
    public var id: String { runID }
    public let runID: String
    public let kind: SettingsMemoryV2HistoryRunKind
    public let at: String
    public let deviceLabel: String
    public let summary: String
    public let revertible: Bool
    public let revertedBy: String?
    public let files: [SettingsMemoryV2HistoryRunFileDiff]

    public init(
        runID: String, kind: SettingsMemoryV2HistoryRunKind, at: String, deviceLabel: String,
        summary: String, revertible: Bool, revertedBy: String?, files: [SettingsMemoryV2HistoryRunFileDiff]
    ) {
        self.runID = runID; self.kind = kind; self.at = at; self.deviceLabel = deviceLabel
        self.summary = summary; self.revertible = revertible; self.revertedBy = revertedBy; self.files = files
    }
}

public struct SettingsMemoryV2PromptSlot: Identifiable, Equatable, Sendable {
    public var id: String { slot }
    public let slot: String
    public let path: String?
    public let charsUsed: Int
    public let charsBudget: Int
    public let truncatedChars: Int
    public let included: Bool
    public let reason: String?

    public init(slot: String, path: String?, charsUsed: Int, charsBudget: Int, truncatedChars: Int, included: Bool, reason: String?) {
        self.slot = slot; self.path = path; self.charsUsed = charsUsed; self.charsBudget = charsBudget
        self.truncatedChars = truncatedChars; self.included = included; self.reason = reason
    }
}

public struct SettingsMemoryV2BotConfig: Identifiable, Equatable, Sendable {
    public var id: String { botID }
    public let botID: String
    public let name: String
    public let excludeSharedMemory: Bool
    public let botMemoryCharsUsed: Int
    public let botMemoryCharsBudget: Int

    public init(botID: String, name: String, excludeSharedMemory: Bool, botMemoryCharsUsed: Int, botMemoryCharsBudget: Int) {
        self.botID = botID; self.name = name; self.excludeSharedMemory = excludeSharedMemory
        self.botMemoryCharsUsed = botMemoryCharsUsed; self.botMemoryCharsBudget = botMemoryCharsBudget
    }
}

public struct SettingsMemoryV2SyncPeer: Identifiable, Equatable, Sendable {
    public var id: String { deviceID }
    public let deviceID: String
    public let name: String
    public let connected: Bool
    public let lastSyncAt: String?

    public init(deviceID: String, name: String, connected: Bool, lastSyncAt: String?) {
        self.deviceID = deviceID; self.name = name; self.connected = connected; self.lastSyncAt = lastSyncAt
    }
}

public struct SettingsMemoryV2Semantic: Equatable, Sendable {
    public let enabled: Bool
    public let state: SettingsMemoryV2SemanticState
    public let modelLabel: String
    public let downloadPercent: Double?
    public let indexedSections: Int
    public let ramBytes: Int
    public let error: String?

    public init(enabled: Bool, state: SettingsMemoryV2SemanticState, modelLabel: String, downloadPercent: Double?, indexedSections: Int, ramBytes: Int, error: String?) {
        self.enabled = enabled; self.state = state; self.modelLabel = modelLabel
        self.downloadPercent = downloadPercent; self.indexedSections = indexedSections; self.ramBytes = ramBytes; self.error = error
    }
}

public struct SettingsMemoryV2Sync: Equatable, Sendable {
    public let enabled: Bool
    public let pendingRemovals: Int
    public let peers: [SettingsMemoryV2SyncPeer]

    public init(enabled: Bool, pendingRemovals: Int, peers: [SettingsMemoryV2SyncPeer]) {
        self.enabled = enabled; self.pendingRemovals = pendingRemovals; self.peers = peers
    }
}

public struct SettingsMemoryV2StorageBreakdown: Equatable, Sendable {
    public let filesBytes: Int
    public let historyBytes: Int
    public let searchIndexBytes: Int
    public let syncQueueBytes: Int
    public let quotaBytes: Int

    public init(filesBytes: Int, historyBytes: Int, searchIndexBytes: Int, syncQueueBytes: Int, quotaBytes: Int) {
        self.filesBytes = filesBytes; self.historyBytes = historyBytes
        self.searchIndexBytes = searchIndexBytes; self.syncQueueBytes = syncQueueBytes; self.quotaBytes = quotaBytes
    }
}

public struct SettingsMemoryV2ExternalSourceItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let state: String
    public let fileCount: Int
    public let lastIndexedAt: String?

    public init(id: String, label: String, state: String, fileCount: Int, lastIndexedAt: String?) {
        self.id = id; self.label = label; self.state = state; self.fileCount = fileCount; self.lastIndexedAt = lastIndexedAt
    }
}

public enum SettingsMemoryV2ExternalSourcesState: Equatable, Sendable {
    case ready([SettingsMemoryV2ExternalSourceItem])
    case error
}

public struct SettingsMemoryV2Snapshot: Equatable, Sendable {
    public let deviceID: String?
    public let deviceLabel: String
    public let memoryEnabled: Bool
    public let hasGitDir: Bool
    public let syncedDeviceCount: Int
    public let totalDeviceCount: Int
    public let episodicRetention: String
    public let dreamEnabled: Bool
    public let dreamRequireL1Approval: Bool
    public let dreamLeaderDevice: String
    public let isDreamLeader: Bool
    public let dreamLastRunAt: String?
    public let dreamPendingSessions: Int
    public let dreamStage: SettingsMemoryV2DreamStage?
    public let semantic: SettingsMemoryV2Semantic
    public let sync: SettingsMemoryV2Sync
    public let storage: SettingsMemoryV2StorageBreakdown
    public let externalSources: SettingsMemoryV2ExternalSourcesState?
    public let files: [SettingsMemoryV2FileItem]
    public let historyRuns: [SettingsMemoryV2HistoryRun]
    public let bots: [SettingsMemoryV2BotConfig]
    public let botConfigurationAvailable: Bool
    public let effectivePromptSlots: [SettingsMemoryV2PromptSlot]

    public init(
        deviceID: String?, deviceLabel: String, memoryEnabled: Bool, hasGitDir: Bool,
        syncedDeviceCount: Int, totalDeviceCount: Int, episodicRetention: String,
        dreamEnabled: Bool, dreamRequireL1Approval: Bool, dreamLeaderDevice: String,
        isDreamLeader: Bool, dreamLastRunAt: String?, dreamPendingSessions: Int,
        dreamStage: SettingsMemoryV2DreamStage?, semantic: SettingsMemoryV2Semantic,
        sync: SettingsMemoryV2Sync, storage: SettingsMemoryV2StorageBreakdown,
        externalSources: SettingsMemoryV2ExternalSourcesState?, files: [SettingsMemoryV2FileItem],
        historyRuns: [SettingsMemoryV2HistoryRun], bots: [SettingsMemoryV2BotConfig],
        botConfigurationAvailable: Bool = true, effectivePromptSlots: [SettingsMemoryV2PromptSlot]
    ) {
        self.deviceID = deviceID; self.deviceLabel = deviceLabel; self.memoryEnabled = memoryEnabled
        self.hasGitDir = hasGitDir; self.syncedDeviceCount = syncedDeviceCount; self.totalDeviceCount = totalDeviceCount
        self.episodicRetention = episodicRetention; self.dreamEnabled = dreamEnabled
        self.dreamRequireL1Approval = dreamRequireL1Approval; self.dreamLeaderDevice = dreamLeaderDevice
        self.isDreamLeader = isDreamLeader; self.dreamLastRunAt = dreamLastRunAt; self.dreamPendingSessions = dreamPendingSessions
        self.dreamStage = dreamStage; self.semantic = semantic; self.sync = sync; self.storage = storage
        self.externalSources = externalSources; self.files = files; self.historyRuns = historyRuns
        self.bots = bots; self.botConfigurationAvailable = botConfigurationAvailable
        self.effectivePromptSlots = effectivePromptSlots
    }

    /// SettingsMemoryRouteScreen.tsx:460-467 overlays live settings feed values on the snapshot.
    public func applying(liveSettings: GoatCoreMemorySettings) -> Self {
        Self(
            deviceID: deviceID, deviceLabel: deviceLabel, memoryEnabled: liveSettings.memoryEnabled,
            hasGitDir: hasGitDir, syncedDeviceCount: syncedDeviceCount, totalDeviceCount: totalDeviceCount,
            episodicRetention: liveSettings.episodicRetention, dreamEnabled: liveSettings.dreamEnabled,
            dreamRequireL1Approval: liveSettings.dreamRequireL1Approval, dreamLeaderDevice: dreamLeaderDevice,
            isDreamLeader: isDreamLeader, dreamLastRunAt: dreamLastRunAt, dreamPendingSessions: dreamPendingSessions,
            dreamStage: dreamStage, semantic: semantic, sync: sync, storage: storage,
            externalSources: externalSources, files: files, historyRuns: historyRuns, bots: bots,
            botConfigurationAvailable: botConfigurationAvailable, effectivePromptSlots: effectivePromptSlots
        )
    }
}

public struct SettingsMemoryAccessibleDiffLine: Equatable, Sendable {
    public enum Kind: Equatable, Sendable { case add, remove, context }
    public let kind: Kind
    public let text: String
    public init(kind: Kind, text: String) { self.kind = kind; self.text = text }
}

public struct SettingsMemoryV2FileSection: Identifiable, Equatable, Sendable {
    public var id: SettingsMemoryV2FileGroup { group }
    public let group: SettingsMemoryV2FileGroup
    public let label: String
    public let files: [SettingsMemoryV2FileItem]
    public init(group: SettingsMemoryV2FileGroup, label: String, files: [SettingsMemoryV2FileItem]) {
        self.group = group; self.label = label; self.files = files
    }
}

public struct SettingsMemoryHistoryDayGroup: Identifiable, Equatable, Sendable {
    public var id: String { dayLabel }
    public let dayLabel: String
    public let runs: [SettingsMemoryV2HistoryRun]
    public init(dayLabel: String, runs: [SettingsMemoryV2HistoryRun]) {
        self.dayLabel = dayLabel; self.runs = runs
    }
}
