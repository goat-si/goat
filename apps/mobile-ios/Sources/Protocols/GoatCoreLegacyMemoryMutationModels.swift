import Foundation

// packages/contracts/src/memory.ts:824-830,1274-1304,1673-1698.
public struct GoatCoreLegacyMemoryForgetInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let operationId: String
    public let memoryId: String
    public let expectedHeads: [String]
    public let includeFailureDetails: Bool?

    public init(memorySpaceId: String, operationId: String, memoryId: String, expectedHeads: [String], includeFailureDetails: Bool? = nil) {
        self.memorySpaceId = memorySpaceId; self.operationId = operationId; self.memoryId = memoryId
        self.expectedHeads = expectedHeads; self.includeFailureDetails = includeFailureDetails
    }
}

public struct GoatCoreLegacyMemoryCapacityExceeded: Codable, Equatable, Sendable {
    public let code: String
    public let dimension: String
    public let current: Int
    public let limit: Int
    public let reclaimable: Int
}

public struct GoatCoreLegacyMemoryForgetExpansion: Codable, Equatable, Sendable {
    public let requestDigest: String
    public let operationId: String
    public let operationDigest: String
    public let status: String
}

public struct GoatCoreLegacyMemoryForgetRetry: Codable, Equatable, Sendable {
    public let operationId: String
    public let operationDigest: String
}

public struct GoatCoreLegacyMemoryMutationReceipt: Codable, Equatable, Sendable {
    public let operationId: String
    public let memoryId: String
    public let outcome: String
    public let failureCode: String?
    public let capacity: GoatCoreLegacyMemoryCapacityExceeded?
    public let forgetExpansion: GoatCoreLegacyMemoryForgetExpansion?
    public let forgetRetryOf: GoatCoreLegacyMemoryForgetRetry?
    public let revisionId: String?
    public let pendingSync: Bool

    public init(operationId: String, memoryId: String, outcome: String, failureCode: String? = nil,
                capacity: GoatCoreLegacyMemoryCapacityExceeded? = nil, forgetExpansion: GoatCoreLegacyMemoryForgetExpansion? = nil,
                forgetRetryOf: GoatCoreLegacyMemoryForgetRetry? = nil, revisionId: String?, pendingSync: Bool) {
        self.operationId = operationId; self.memoryId = memoryId; self.outcome = outcome; self.failureCode = failureCode
        self.capacity = capacity; self.forgetExpansion = forgetExpansion; self.forgetRetryOf = forgetRetryOf
        self.revisionId = revisionId; self.pendingSync = pendingSync
    }

    private enum CodingKeys: String, CodingKey {
        case operationId, memoryId, outcome, failureCode, capacity, forgetExpansion, forgetRetryOf, revisionId, pendingSync
    }
    private var hasValidOutcome: Bool {
        ["accepted", "noop", "conflicted", "deleted", "rejected"].contains(outcome) &&
        ((outcome == "rejected") == (failureCode != nil)) &&
        ((failureCode == "capacity_exceeded") == (capacity != nil)) &&
        (capacity == nil || (capacity?.code == "capacity_exceeded" && (capacity?.current ?? -1) >= 0 &&
            (capacity?.limit ?? 0) > 0 && (capacity?.reclaimable ?? -1) >= 0))
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        operationId = try container.decode(String.self, forKey: .operationId)
        memoryId = try container.decode(String.self, forKey: .memoryId)
        outcome = try container.decode(String.self, forKey: .outcome)
        failureCode = try container.decodeIfPresent(String.self, forKey: .failureCode)
        capacity = try container.decodeIfPresent(GoatCoreLegacyMemoryCapacityExceeded.self, forKey: .capacity)
        forgetExpansion = try container.decodeIfPresent(GoatCoreLegacyMemoryForgetExpansion.self, forKey: .forgetExpansion)
        forgetRetryOf = try container.decodeIfPresent(GoatCoreLegacyMemoryForgetRetry.self, forKey: .forgetRetryOf)
        revisionId = try container.decode(String?.self, forKey: .revisionId)
        pendingSync = try container.decode(Bool.self, forKey: .pendingSync)
        guard hasValidOutcome else {
            throw DecodingError.dataCorruptedError(forKey: .outcome, in: container, debugDescription: "Invalid memory mutation receipt")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard hasValidOutcome else {
            throw EncodingError.invalidValue(outcome, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory mutation receipt"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(operationId, forKey: .operationId)
        try container.encode(memoryId, forKey: .memoryId)
        try container.encode(outcome, forKey: .outcome)
        try container.encodeIfPresent(failureCode, forKey: .failureCode)
        try container.encodeIfPresent(capacity, forKey: .capacity)
        try container.encodeIfPresent(forgetExpansion, forKey: .forgetExpansion)
        try container.encodeIfPresent(forgetRetryOf, forKey: .forgetRetryOf)
        try container.encode(revisionId, forKey: .revisionId)
        try container.encode(pendingSync, forKey: .pendingSync)
    }
}
