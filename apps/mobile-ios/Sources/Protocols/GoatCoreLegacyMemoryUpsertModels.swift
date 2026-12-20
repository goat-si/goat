import Foundation

// packages/contracts/src/memory.ts:156-167,277-281,321-328,363-370,1237-1240,1673-1698.
public struct GoatCoreLegacyMemoryThreadRef: Codable, Equatable, Sendable {
    public let environmentId: String
    public let threadId: String
    public init(environmentId: String, threadId: String) { self.environmentId = environmentId; self.threadId = threadId }
}

public enum GoatCoreLegacyMemoryScope: Codable, Equatable, Sendable {
    case user
    case project(projectKey: GoatCoreLegacyMemoryProjectKey)
    case thread(thread: GoatCoreLegacyMemoryThreadRef, projectKey: GoatCoreLegacyMemoryProjectKey?)

    private enum CodingKeys: String, CodingKey { case kind, projectKey, thread }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "user": self = .user
        case "project": self = .project(projectKey: try container.decode(GoatCoreLegacyMemoryProjectKey.self, forKey: .projectKey))
        case "thread": self = .thread(thread: try container.decode(GoatCoreLegacyMemoryThreadRef.self, forKey: .thread),
            projectKey: try container.decodeIfPresent(GoatCoreLegacyMemoryProjectKey.self, forKey: .projectKey))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "Unknown memory scope")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .user: try container.encode("user", forKey: .kind)
        case .project(let key):
            try container.encode("project", forKey: .kind); try container.encode(key, forKey: .projectKey)
        case .thread(let thread, let key):
            try container.encode("thread", forKey: .kind); try container.encode(thread, forKey: .thread)
            try container.encodeIfPresent(key, forKey: .projectKey)
        }
    }
}

public struct GoatCoreLegacyMemorySourceWatermark: Codable, Equatable, Sendable {
    public let fromEventId: String
    public let toEventId: String
    public let throughSequence: Int
    public init(fromEventId: String, toEventId: String, throughSequence: Int) {
        self.fromEventId = fromEventId; self.toEventId = toEventId; self.throughSequence = throughSequence
    }
}

public struct GoatCoreLegacyMemoryEvidence: Codable, Equatable, Sendable {
    public let origin: String
    public let sourceThread: GoatCoreLegacyMemoryThreadRef?
    public let watermark: GoatCoreLegacyMemorySourceWatermark?
    public let messageIds: [String]
    public let importSourceId: String?
    public init(origin: String, sourceThread: GoatCoreLegacyMemoryThreadRef? = nil, watermark: GoatCoreLegacyMemorySourceWatermark? = nil,
                messageIds: [String], importSourceId: String? = nil) {
        self.origin = origin; self.sourceThread = sourceThread; self.watermark = watermark
        self.messageIds = messageIds; self.importSourceId = importSourceId
    }
}

public struct GoatCoreLegacyMemoryPayload: Codable, Equatable, Sendable {
    public let text: String
    public let evidence: [GoatCoreLegacyMemoryEvidence]
    public let derivedFromMemoryRevisions: [String]
    public init(text: String, evidence: [GoatCoreLegacyMemoryEvidence], derivedFromMemoryRevisions: [String]) {
        self.text = text; self.evidence = evidence; self.derivedFromMemoryRevisions = derivedFromMemoryRevisions
    }
}

public struct GoatCoreLegacyMemoryCausalBoundary: Codable, Equatable, Sendable {
    public let checkpointSequence: Int
    public let boundaryId: String
    public init(checkpointSequence: Int, boundaryId: String) { self.checkpointSequence = checkpointSequence; self.boundaryId = boundaryId }
}

public struct GoatCoreLegacyMemoryUpsertInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let operationId: String
    public let memoryId: String
    public let expectedHeads: [String]
    public let scope: GoatCoreLegacyMemoryScope
    public let assertionKind: String
    public let payload: GoatCoreLegacyMemoryPayload
    public let baseBoundary: GoatCoreLegacyMemoryCausalBoundary?
    public let includeFailureDetails: Bool?

    public init(memorySpaceId: String, operationId: String, memoryId: String, expectedHeads: [String],
                scope: GoatCoreLegacyMemoryScope, assertionKind: String, payload: GoatCoreLegacyMemoryPayload,
                baseBoundary: GoatCoreLegacyMemoryCausalBoundary?, includeFailureDetails: Bool? = nil) {
        self.memorySpaceId = memorySpaceId; self.operationId = operationId; self.memoryId = memoryId
        self.expectedHeads = expectedHeads; self.scope = scope; self.assertionKind = assertionKind
        self.payload = payload; self.baseBoundary = baseBoundary; self.includeFailureDetails = includeFailureDetails
    }
    private enum CodingKeys: String, CodingKey {
        case memorySpaceId, operationId, memoryId, expectedHeads, scope, assertionKind, payload, baseBoundary, includeFailureDetails
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        operationId = try container.decode(String.self, forKey: .operationId)
        memoryId = try container.decode(String.self, forKey: .memoryId)
        expectedHeads = try container.decode([String].self, forKey: .expectedHeads)
        scope = try container.decode(GoatCoreLegacyMemoryScope.self, forKey: .scope)
        assertionKind = try container.decode(String.self, forKey: .assertionKind)
        payload = try container.decode(GoatCoreLegacyMemoryPayload.self, forKey: .payload)
        baseBoundary = try container.decode(GoatCoreLegacyMemoryCausalBoundary?.self, forKey: .baseBoundary)
        includeFailureDetails = try container.decodeIfPresent(Bool.self, forKey: .includeFailureDetails)
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId); try container.encode(operationId, forKey: .operationId)
        try container.encode(memoryId, forKey: .memoryId); try container.encode(expectedHeads, forKey: .expectedHeads)
        try container.encode(scope, forKey: .scope); try container.encode(assertionKind, forKey: .assertionKind)
        try container.encode(payload, forKey: .payload); try container.encode(baseBoundary, forKey: .baseBoundary)
        try container.encodeIfPresent(includeFailureDetails, forKey: .includeFailureDetails)
    }
}
