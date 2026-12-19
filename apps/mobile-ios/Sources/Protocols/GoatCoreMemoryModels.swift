import Foundation

// RN hostMemoryClient.ts:15-69. These are host responses, not fabricated local state.
public struct GoatCoreMemoryFileEntry: Codable, Equatable, Sendable {
    public let path: String
    public let kind: String
    public let bytes: Int
    public let revision: String
    public let updatedAt: String
    public let synced: Bool
    public let virtualMerged: Bool
    public let hasConflict: Bool
    public let provenance: String?
    public let title: String?
    public let subtitle: String?
    public let summary: String?
}

public struct GoatCoreMemoryFileDocument: Codable, Equatable, Sendable {
    public let path: String
    public let kind: String
    public let content: String
    public let revision: String
    public let bytes: Int
    public let updatedAt: String
    public let synced: Bool
    public let virtualMerged: Bool
    public let conflicts: [String]
}

public struct GoatCoreMemorySearchResult: Codable, Equatable, Sendable {
    public struct Hit: Codable, Equatable, Sendable {
        public let path: String
        public let snippet: String
    }

    public let query: String
    public let hits: [Hit]
    public let incomplete: Bool
    public let scannedFiles: Int
}

public struct GoatCoreMemoryStatus: Codable, Equatable, Sendable {
    public let enabled: Bool
    public let syncEnabled: Bool
    public let deviceId: String
    public let fileCount: Int
    public let conflictCount: Int
    public let tombstoneCount: Int
    public let updatedAt: String
}

public struct GoatCoreMemorySnapshot: Codable, Equatable, Sendable {
    public let status: GoatCoreMemoryStatus?
    public let files: [GoatCoreMemoryFileEntry]
    public let available: Bool
}
