import Foundation

// packages/contracts/src/memory.ts:132-143,242-274,277-320,338-420,574-630,1628-1634.
public struct GoatCoreLegacyMemoryReadInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let includeMarks: Bool?
    public let includeScopeVersion: Bool?
    public init(memorySpaceId: String, memoryId: String, includeMarks: Bool? = nil, includeScopeVersion: Bool? = nil) {
        self.memorySpaceId = memorySpaceId; self.memoryId = memoryId
        self.includeMarks = includeMarks; self.includeScopeVersion = includeScopeVersion
    }
}

public struct GoatCoreLegacyMemoryDeferredStatus: Codable, Equatable, Sendable {
    public let kind: String
    public let state: String
    public let reason: String?
    public let revisionId: String?
    public let generation: Int
    public let sinceAtUtc: String?
    private enum CodingKeys: String, CodingKey { case kind, state, reason, revisionId, generation, sinceAtUtc }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        kind = try container.decode(String.self, forKey: .kind)
        state = try container.decode(String.self, forKey: .state)
        reason = try container.decode(String?.self, forKey: .reason)
        revisionId = try container.decode(String?.self, forKey: .revisionId)
        generation = try container.decode(Int.self, forKey: .generation)
        sinceAtUtc = try container.decode(String?.self, forKey: .sinceAtUtc)
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(kind, forKey: .kind); try container.encode(state, forKey: .state)
        try container.encode(reason, forKey: .reason); try container.encode(revisionId, forKey: .revisionId)
        try container.encode(generation, forKey: .generation); try container.encode(sinceAtUtc, forKey: .sinceAtUtc)
    }
}

public struct GoatCoreLegacyMemoryAvailability: Codable, Equatable, Sendable {
    public let exposure: String
    public let reasons: [String]
    public let deferred: [GoatCoreLegacyMemoryDeferredStatus]
    public let cleanupPending: Bool
}

public enum GoatCoreLegacyMemoryModelOptionValue: Codable, Equatable, Sendable {
    case string(String)
    case boolean(Bool)
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if let value = try? container.decode(Bool.self) { self = .boolean(value) }
        else { self = .string(try container.decode(String.self)) }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self { case .string(let value): try container.encode(value); case .boolean(let value): try container.encode(value) }
    }
}

public struct GoatCoreLegacyMemoryModelOption: Codable, Equatable, Sendable {
    public let id: String
    public let value: GoatCoreLegacyMemoryModelOptionValue
}
public struct GoatCoreLegacyMemoryModelSelection: Codable, Equatable, Sendable {
    public let instanceId: String
    public let model: String
    public let options: [GoatCoreLegacyMemoryModelOption]?
    public init(instanceId: String, model: String, options: [GoatCoreLegacyMemoryModelOption]? = nil) {
        self.instanceId = instanceId; self.model = model; self.options = options
    }
}
public struct GoatCoreLegacyMemorySourceKey: Codable, Equatable, Sendable {
    public let environmentId: String
    public let sourceId: String
    public let sourceItemKey: String
}
public struct GoatCoreLegacyMemoryImportSource: Codable, Equatable, Sendable {
    public let sourceId: String
    public let format: String
    public let parserVersion: String
    public let sourceLocator: String
    public let sourceItemKey: String
    public let sourceFingerprint: String
    public let contentFingerprint: String
    public let sourceAliases: [GoatCoreLegacyMemorySourceKey]
    public let acceptedContentFingerprints: [String]
    public let commitOid: String?
}
public struct GoatCoreLegacyMemoryProvenance: Codable, Equatable, Sendable {
    public let environmentId: String
    public let unverified: Bool?
    public let originThreadId: String?
    public let upsertRequestDigest: String?
    public let providerInstanceId: String?
    public let provider: String?
    public let requestedModelSelection: GoatCoreLegacyMemoryModelSelection?
    public let effectiveModel: String?
    public let sourceThread: GoatCoreLegacyMemoryThreadRef?
    public let sourceWatermark: GoatCoreLegacyMemorySourceWatermark?
    public let importSource: GoatCoreLegacyMemoryImportSource?
}
public struct GoatCoreLegacyMemoryRevision: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let revisionId: String
    public let operationId: String
    public let parents: [String]
    public let scope: GoatCoreLegacyMemoryScope
    public let payloadRef: String
    public let assertionKind: String
    public let provenance: GoatCoreLegacyMemoryProvenance
    public let createdAtUtc: String
}
public struct GoatCoreLegacyMemoryConflict: Codable, Equatable, Sendable {
    public let conflictId: String
    public let memorySpaceId: String
    public let memoryId: String
    public let heads: [String]
    public let status: String
    public let failureCode: String?
}
public struct GoatCoreLegacyMemoryContentSuppression: Codable, Equatable, Sendable {
    public let scope: GoatCoreLegacyMemoryScope
    public let assertionKind: String
    public let contentFingerprint: String
}
public struct GoatCoreLegacyMemorySourceExclusion: Codable, Equatable, Sendable {
    public let sourceThread: GoatCoreLegacyMemoryThreadRef
    public let sourceWatermark: GoatCoreLegacyMemorySourceWatermark
    public let messageIds: [String]
}
public struct GoatCoreLegacyMemoryTombstone: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let deleteOperationId: String
    public let deletingEnvironmentId: String
    public let deletedAtUtc: String
    public let suppressedSourceKeys: [GoatCoreLegacyMemorySourceKey]
    public let suppressedContent: [GoatCoreLegacyMemoryContentSuppression]
    public let sourceExclusions: [GoatCoreLegacyMemorySourceExclusion]
}
public struct GoatCoreLegacyMemoryRevisionMarks: Codable, Equatable, Sendable {
    public let provenance: String?
    public let originThreadId: String?
}

/// The status selects exactly one arm; invalid or body-bearing forgotten items fail decoding.
public struct GoatCoreLegacyMemoryItem: Codable, Equatable, Sendable {
    public let scopeVersion: Int?
    public let marks: GoatCoreLegacyMemoryRevisionMarks?
    public let memorySpaceId: String
    public let memoryId: String
    public let pendingSync: Bool
    public let localAvailability: GoatCoreLegacyMemoryAvailability
    public let status: String
    public let scope: GoatCoreLegacyMemoryScope?
    public let revision: GoatCoreLegacyMemoryRevision?
    public let payload: GoatCoreLegacyMemoryPayload?
    public let conflict: GoatCoreLegacyMemoryConflict?
    public let tombstone: GoatCoreLegacyMemoryTombstone?
    public let failureCode: String?

    private enum CodingKeys: String, CodingKey {
        case scopeVersion, marks, memorySpaceId, memoryId, pendingSync, localAvailability, status, scope, revision, payload, conflict, tombstone, failureCode
    }
    init(scopeVersion: Int? = nil, memorySpaceId: String, memoryId: String, pendingSync: Bool, localAvailability: GoatCoreLegacyMemoryAvailability,
         status: String, scope: GoatCoreLegacyMemoryScope? = nil, revision: GoatCoreLegacyMemoryRevision? = nil,
         payload: GoatCoreLegacyMemoryPayload? = nil, conflict: GoatCoreLegacyMemoryConflict? = nil,
         tombstone: GoatCoreLegacyMemoryTombstone? = nil, failureCode: String? = nil) {
        self.scopeVersion = scopeVersion; self.marks = nil; self.memorySpaceId = memorySpaceId; self.memoryId = memoryId
        self.pendingSync = pendingSync; self.localAvailability = localAvailability; self.status = status; self.scope = scope
        self.revision = revision; self.payload = payload; self.conflict = conflict; self.tombstone = tombstone; self.failureCode = failureCode
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        scopeVersion = try container.decodeIfPresent(Int.self, forKey: .scopeVersion)
        marks = try container.decodeIfPresent(GoatCoreLegacyMemoryRevisionMarks.self, forKey: .marks)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        memoryId = try container.decode(String.self, forKey: .memoryId)
        pendingSync = try container.decode(Bool.self, forKey: .pendingSync)
        localAvailability = try container.decode(GoatCoreLegacyMemoryAvailability.self, forKey: .localAvailability)
        status = try container.decode(String.self, forKey: .status)
        scope = try container.decodeIfPresent(GoatCoreLegacyMemoryScope.self, forKey: .scope)
        revision = try container.decodeIfPresent(GoatCoreLegacyMemoryRevision.self, forKey: .revision)
        payload = try container.decodeIfPresent(GoatCoreLegacyMemoryPayload.self, forKey: .payload)
        conflict = try container.decodeIfPresent(GoatCoreLegacyMemoryConflict.self, forKey: .conflict)
        tombstone = try container.decodeIfPresent(GoatCoreLegacyMemoryTombstone.self, forKey: .tombstone)
        failureCode = try container.decodeIfPresent(String.self, forKey: .failureCode)
        let valid: Bool
        switch status {
        case "active": valid = scope != nil && revision?.scope == scope && revision?.memorySpaceId == memorySpaceId && revision?.memoryId == memoryId && payload != nil && conflict == nil && tombstone == nil && failureCode == nil && localAvailability.exposure == "visible"
        case "quarantined": valid = scope != nil && conflict?.memorySpaceId == memorySpaceId && conflict?.memoryId == memoryId && revision == nil && payload == nil && tombstone == nil && failureCode == nil && localAvailability.exposure == "held"
        case "forgotten": valid = tombstone?.memorySpaceId == memorySpaceId && tombstone?.memoryId == memoryId && scope == nil && revision == nil && payload == nil && conflict == nil && failureCode == nil && localAvailability.exposure == "forgotten"
        case "blocked": valid = scope != nil && failureCode != nil && revision == nil && payload == nil && conflict == nil && tombstone == nil && localAvailability.exposure == "held"
        default: valid = false
        }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .status, in: container, debugDescription: "Invalid legacy memory item") }
    }
}
