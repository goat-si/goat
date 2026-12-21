import Foundation

// GOAT 2 Memory wire models, packages/contracts-rs/src/generated/MemoryHistoryRun*.ts.
public struct GoatCoreMemoryHistoryRunFile: Codable, Equatable, Sendable {
    public let pageId: String
    public let path: String
    public let beforeRevision: String?
    public let afterRevision: String?
    public let unifiedDiff: String
    public let factsAdded: Int
    public let factsMovedToHistory: Int
    public let factsRemoved: Int
}

public struct GoatCoreMemoryHistoryRun: Codable, Equatable, Sendable {
    public let runId: String
    public let kind: String
    public let at: String
    public let actor: String
    public let deviceId: String
    public let summary: String
    public let revertible: Bool
    public let revertedBy: String?
    public let files: [GoatCoreMemoryHistoryRunFile]
}

public struct GoatCoreMemoryPromptSlot: Codable, Equatable, Sendable {
    public let slot: String
    public let path: String?
    public let charsUsed: Int
    public let charsBudget: Int
    public let truncatedChars: Int
    public let included: Bool
    public let reason: String?
}

public struct GoatCoreMemoryEffectivePrompt: Codable, Equatable, Sendable {
    public let botId: String?
    public let excludeSharedMemory: Bool
    public let l1Hash: String
    public let slots: [GoatCoreMemoryPromptSlot]
    public let rendered: String
}

public struct GoatCoreMemoryEditResult: Codable, Equatable, Sendable {
    public let path: String
    public let revision: String
    public let previousRevision: String?
    public let bytes: Int
    public let created: Bool
}

public struct GoatCoreMemoryRemoveResult: Codable, Equatable, Sendable {
    public let path: String
    public let runId: String
    public let removed: Bool
}

public struct GoatCoreMemoryForgetResult: Codable, Equatable, Sendable {
    public let tombstoneId: String
    public let removedFiles: [String]
    public let updatedFiles: [String]
    public let scrubbedHistoryEntries: Int
    public let purgedOps: Int
    public let removedConflicts: Int
    public let noop: Bool
    public let externalUntouched: [String]?
}
