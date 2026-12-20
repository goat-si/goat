import Foundation

// packages/contracts-rs/src/generated/MemoryExternalSourcesResult.ts.
public struct GoatCoreMemoryExternalSkipCounts: Codable, Equatable, Sendable {
    public let tooLarge: Int
    public let secret: Int
    public let denied: Int
    public let symlink: Int
    public let unreadable: Int
    public let forgotten: Int
    public let truncated: Bool
}

public struct GoatCoreMemoryExternalSource: Codable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let path: String
    public let addedAt: String
    public let state: String
    public let fileCount: Int
    public let indexedBytes: Int
    public let skipped: GoatCoreMemoryExternalSkipCounts
    public let lastIndexedAt: String?
    public let error: String?
}

public struct GoatCoreMemoryExternalSources: Codable, Equatable, Sendable {
    public let sources: [GoatCoreMemoryExternalSource]
    public let supported: Bool
}
