import Foundation

// Fields read by RN Goat2Memory.ts:135-205 from MemoryStatusSnapshot.
public struct GoatCoreMemoryBudget: Codable, Equatable, Sendable {
    public let filesBytes: Int
    public let filesHardBytes: Int
    public let historyBytes: Int
    public let indexBytes: Int
    public let syncJournalBytes: Int
    public let syncJournalHardBytes: Int
    public let inboxBytes: Int
}

public struct GoatCoreMemoryPeer: Codable, Equatable, Sendable {
    public let deviceId: String
    public let name: String?
    public let state: String
    public let lastSyncedAt: String?
}

public struct GoatCoreMemorySync: Codable, Equatable, Sendable {
    public let peers: [GoatCoreMemoryPeer]
}

public struct GoatCoreMemorySemantic: Codable, Equatable, Sendable {
    public let enabled: Bool
    public let state: String
    public let downloadPercent: Double?
    public let indexedChunks: Int
    public let ramBytes: Int
    public let error: String?
}

public struct GoatCoreMemoryLiveStatus: Codable, Equatable, Sendable {
    public let enabled: Bool
    public let syncEnabled: Bool
    public let deviceId: String
    public let tombstoneCount: Int
    public let indexError: String?
    public let budget: GoatCoreMemoryBudget
    public let sync: GoatCoreMemorySync
    public let semantic: GoatCoreMemorySemantic?
    public let episodicRetention: String?
    public let dreamEnabled: Bool?
    public let dreamRequireL1Approval: Bool?
    public let dreamLeaderDevice: String?
    public let dreamPendingSessions: Int?
    public let dreamLastRunAt: String?
    public let dreamStage: String?
    public let hasGitDir: Bool?
}
