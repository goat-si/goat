import Foundation

// GOAT 2 search differs from the library adapter's smaller HostMemorySearchResult.
// packages/contracts-rs/src/generated/MemorySearch{Hit,Result}.ts.
public struct GoatCoreMemoryExternalSourceRef: Codable, Equatable, Sendable {
    public let sourceId: String
    public let label: String
}

public struct GoatCoreMemorySearchHit: Codable, Equatable, Sendable {
    public let path: String
    public let kind: String
    public let line: Int
    public let endLine: Int
    public let excerpt: String
    public let matchKind: String
    public let score: Double
    public let revision: String
    public let updatedAt: String
    public let externalSource: GoatCoreMemoryExternalSourceRef?
}

public struct GoatCoreMemoryFullSearchResult: Codable, Equatable, Sendable {
    public let query: String
    public let hits: [GoatCoreMemorySearchHit]
    public let incomplete: Bool
    public let incompleteReasons: [String]
    public let scannedFiles: Int
}

public struct GoatCoreMemoryBotResetResult: Codable, Equatable, Sendable {
    public let botId: String
    public let removedFiles: [String]
    public let removedCount: Int
    public let scrubbedHistoryEntries: Int
    public let sessionsInvalidated: Int
}
