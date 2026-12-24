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
    public let entityKind: String?

    public init(path: String, kind: String, bytes: Int, revision: String, updatedAt: String,
                synced: Bool, virtualMerged: Bool, hasConflict: Bool, provenance: String? = nil,
                title: String? = nil, subtitle: String? = nil, summary: String? = nil, entityKind: String? = nil) {
        self.path = path
        self.kind = kind
        self.bytes = bytes
        self.revision = revision
        self.updatedAt = updatedAt
        self.synced = synced
        self.virtualMerged = virtualMerged
        self.hasConflict = hasConflict
        self.provenance = provenance
        self.title = title
        self.subtitle = subtitle
        self.summary = summary
        self.entityKind = entityKind
    }
}

// packages/contracts-rs/src/generated/MemoryHistoryEntry.ts; readFile includes these on request.
public struct GoatCoreMemoryHistoryEntry: Codable, Equatable, Sendable {
    public let revision: String
    public let previousRevision: String?
    public let at: String
    public let actor: String
    public let source: String?
    public let content: String

    public init(revision: String, previousRevision: String? = nil, at: String, actor: String,
                source: String? = nil, content: String) {
        self.revision = revision
        self.previousRevision = previousRevision
        self.at = at
        self.actor = actor
        self.source = source
        self.content = content
    }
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
    public let history: [GoatCoreMemoryHistoryEntry]?

    public init(path: String, kind: String, content: String, revision: String, bytes: Int,
                updatedAt: String, synced: Bool, virtualMerged: Bool, conflicts: [String],
                history: [GoatCoreMemoryHistoryEntry]? = nil) {
        self.path = path
        self.kind = kind
        self.content = content
        self.revision = revision
        self.bytes = bytes
        self.updatedAt = updatedAt
        self.synced = synced
        self.virtualMerged = virtualMerged
        self.conflicts = conflicts
        self.history = history
    }
}

public struct GoatCoreMemorySearchResult: Codable, Equatable, Sendable {
    public struct Hit: Codable, Equatable, Sendable {
        public let path: String
        public let snippet: String
        public init(path: String, snippet: String) {
            self.path = path
            self.snippet = snippet
        }
    }

    public let query: String
    public let hits: [Hit]
    public let incomplete: Bool
    public let scannedFiles: Int

    public init(query: String, hits: [Hit], incomplete: Bool, scannedFiles: Int) {
        self.query = query
        self.hits = hits
        self.incomplete = incomplete
        self.scannedFiles = scannedFiles
    }
}

public struct GoatCoreMemoryStatus: Codable, Equatable, Sendable {
    public let enabled: Bool
    public let syncEnabled: Bool
    public let deviceId: String
    public let fileCount: Int
    public let conflictCount: Int
    public let tombstoneCount: Int
    public let updatedAt: String
    /// The memory folder on that computer. Older hosts leave it out or send it empty.
    public let memoryRootPath: String?

    public init(enabled: Bool, syncEnabled: Bool, deviceId: String, fileCount: Int,
                conflictCount: Int, tombstoneCount: Int, updatedAt: String, memoryRootPath: String? = nil) {
        self.enabled = enabled
        self.syncEnabled = syncEnabled
        self.deviceId = deviceId
        self.fileCount = fileCount
        self.conflictCount = conflictCount
        self.tombstoneCount = tombstoneCount
        self.updatedAt = updatedAt
        self.memoryRootPath = memoryRootPath
    }
}

public struct GoatCoreMemorySnapshot: Codable, Equatable, Sendable {
    public let status: GoatCoreMemoryStatus?
    public let files: [GoatCoreMemoryFileEntry]
    public let available: Bool

    public init(status: GoatCoreMemoryStatus?, files: [GoatCoreMemoryFileEntry], available: Bool) {
        self.status = status
        self.files = files
        self.available = available
    }
}
