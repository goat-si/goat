import Foundation

// packages/contracts/src/memory.ts:925-940,1407-1420,1484-1488,1619-1626.
public struct GoatCoreLegacyMemoryListInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let limit: Int
    public let cursor: String?
    public let scope: GoatCoreLegacyMemoryScope?
    public let includeQuarantined: Bool
    public let includeMarks: Bool?
    public let includeScopeVersion: Bool?
    public let origin: GoatCoreLegacyMemoryThreadRef?

    public init(memorySpaceId: String, limit: Int, cursor: String? = nil, scope: GoatCoreLegacyMemoryScope? = nil,
                includeQuarantined: Bool, includeMarks: Bool? = nil, includeScopeVersion: Bool? = nil,
                origin: GoatCoreLegacyMemoryThreadRef? = nil) {
        self.memorySpaceId = memorySpaceId; self.limit = limit; self.cursor = cursor; self.scope = scope
        self.includeQuarantined = includeQuarantined; self.includeMarks = includeMarks
        self.includeScopeVersion = includeScopeVersion; self.origin = origin
    }
}

// packages/contracts/src/memory.ts:1596-1617; memoryRpc.ts:90-95 returns MemoryPage.
public struct GoatCoreLegacyMemorySearchInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let limit: Int
    public let cursor: String?
    public let scope: GoatCoreLegacyMemoryScope?
    public let query: String
    public let mode: String
    public let includeMarks: Bool?
    public let includeScopeVersion: Bool?
    public let origin: GoatCoreLegacyMemoryThreadRef?

    public init(memorySpaceId: String, limit: Int, cursor: String? = nil, scope: GoatCoreLegacyMemoryScope? = nil,
                query: String, mode: String = "fts", includeMarks: Bool? = nil, includeScopeVersion: Bool? = nil,
                origin: GoatCoreLegacyMemoryThreadRef? = nil) {
        self.memorySpaceId = memorySpaceId; self.limit = limit; self.cursor = cursor; self.scope = scope
        self.query = query; self.mode = mode; self.includeMarks = includeMarks
        self.includeScopeVersion = includeScopeVersion; self.origin = origin
    }
}

public struct GoatCoreLegacyMemoryIndexCoverage: Codable, Equatable, Sendable {
    public let status: String
    public let eligibleItems: Int
    public let indexedItems: Int
    public let unindexedItems: Int
    public let projectionWatermark: Int
}

public struct GoatCoreLegacyMemoryPage: Codable, Equatable, Sendable {
    public let items: [GoatCoreLegacyMemoryItem]
    public let projectionWatermark: Int
    public let nextCursor: String?
    public let indexCoverage: GoatCoreLegacyMemoryIndexCoverage?

    public init(items: [GoatCoreLegacyMemoryItem], projectionWatermark: Int, nextCursor: String?,
                indexCoverage: GoatCoreLegacyMemoryIndexCoverage? = nil) {
        self.items = items; self.projectionWatermark = projectionWatermark
        self.nextCursor = nextCursor; self.indexCoverage = indexCoverage
    }
    private enum CodingKeys: String, CodingKey { case items, projectionWatermark, nextCursor, indexCoverage }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        items = try container.decode([GoatCoreLegacyMemoryItem].self, forKey: .items)
        projectionWatermark = try container.decode(Int.self, forKey: .projectionWatermark)
        nextCursor = try container.decode(String?.self, forKey: .nextCursor)
        indexCoverage = try container.decodeIfPresent(GoatCoreLegacyMemoryIndexCoverage.self, forKey: .indexCoverage)
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(items, forKey: .items); try container.encode(projectionWatermark, forKey: .projectionWatermark)
        try container.encode(nextCursor, forKey: .nextCursor); try container.encodeIfPresent(indexCoverage, forKey: .indexCoverage)
    }
}
