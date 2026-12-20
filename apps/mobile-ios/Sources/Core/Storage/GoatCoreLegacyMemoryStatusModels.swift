import Foundation

/// Preserves the distinction between a required JSON null and a missing key.
@propertyWrapper
public struct GoatCoreRequiredNullable<Value: Codable & Equatable & Sendable>: Codable, Equatable, Sendable {
    public var wrappedValue: Value?
    public init() { self.wrappedValue = nil }
    public init(wrappedValue: Value?) { self.wrappedValue = wrappedValue }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() { wrappedValue = nil } else { wrappedValue = try container.decode(Value.self) }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        if let wrappedValue { try container.encode(wrappedValue) } else { try container.encodeNil() }
    }
}

// packages/contracts/src/memory.ts:942-955,973-982,1016-1045,1057-1135,1168-1193.
public struct GoatCoreLegacyMemoryProcessingStatus: Codable, Equatable, Sendable {
    public let lastReceivedHubSequence: Int
    @GoatCoreRequiredNullable public var receiveLag: Int?
    public let deferred: Int
    @GoatCoreRequiredNullable public var oldestDeferredAtUtc: String?
    public let unindexedItems: Int
    public let scannerHeldItems: Int
    public let scannerPendingItems: Int
    public let missingParentItems: Int
    public let pendingCleanupItems: Int
    public let reportBacklog: Int
    public let reportFailed: Int
    public let hubAdmissionFailures: Int
    public let indexCoverage: GoatCoreLegacyMemoryIndexCoverage
}
public struct GoatCoreLegacyMemoryStorageQuota: Codable, Equatable, Sendable {
    public let dimension: String
    public let current: Int
    public let limit: Int
    public let reclaimable: Int
    public let reserved: Int
    public let warning: String
    public let blockedReasons: [String]
}
public struct GoatCoreLegacyMemoryStorageTableUsage: Codable, Equatable, Sendable {
    public let table: String
    public let rowCount: Int
    public let logicalBytes: Int
    @GoatCoreRequiredNullable public var allocatedBytes: Int?
    public let allocationStatus: String
}
public struct GoatCoreLegacyMemoryCompactionStatus: Codable, Equatable, Sendable {
    @GoatCoreRequiredNullable public var lastRunAtUtc: String?
    public let removedRows: Int
    public let reclaimedLogicalBytes: Int
    public let reclaimableLogicalBytes: Int
    public let blockedReasons: [String]
}
public struct GoatCoreLegacyMemoryFtsAdmissionStatus: Codable, Equatable, Sendable {
    public let state: String
    @GoatCoreRequiredNullable public var changedAtUtc: String?
    @GoatCoreRequiredNullable public var lastMeasuredAtUtc: String?
    @GoatCoreRequiredNullable public var allocatedBytes: Int?
    public let measurementStatus: String
}
public struct GoatCoreLegacyMemoryStorageSample: Codable, Equatable, Sendable {
    public let measuredAtUtc: String
    public let utcDay: String
    public let status: String
    @GoatCoreRequiredNullable public var memoryLogicalBytes: Int?
    @GoatCoreRequiredNullable public var memoryAllocatedBytes: Int?
    @GoatCoreRequiredNullable public var ftsAllocatedBytes: Int?
    @GoatCoreRequiredNullable public var dbFileBytes: Int?
    @GoatCoreRequiredNullable public var walBytes: Int?
    @GoatCoreRequiredNullable public var freelistBytes: Int?
    public let tables: [GoatCoreLegacyMemoryStorageTableUsage]
}
public struct GoatCoreLegacyMemoryStorageDelta: Codable, Equatable, Sendable {
    public let days: Int
    public let metric: String
    public let status: String
    @GoatCoreRequiredNullable public var baselineAtUtc: String?
    @GoatCoreRequiredNullable public var currentAtUtc: String?
    @GoatCoreRequiredNullable public var elapsedMs: Int?
    @GoatCoreRequiredNullable public var deltaBytes: Int?
    @GoatCoreRequiredNullable public var reason: String?
}
public struct GoatCoreLegacyMemoryStorageGrowth: Codable, Equatable, Sendable {
    @GoatCoreRequiredNullable public var current: GoatCoreLegacyMemoryStorageSample?
    public let deltas: [GoatCoreLegacyMemoryStorageDelta]
}
public struct GoatCoreLegacyMemoryStorageStatus: Codable, Equatable, Sendable {
    public let requiredCheckpointBoundBytes: Int?
    public let lastSnapshotBytes: Int?
    public let quotas: [GoatCoreLegacyMemoryStorageQuota]
    public let tables: [GoatCoreLegacyMemoryStorageTableUsage]
    @GoatCoreRequiredNullable public var measuredAtUtc: String?
    @GoatCoreRequiredNullable public var dbFileBytes: Int?
    @GoatCoreRequiredNullable public var walBytes: Int?
    @GoatCoreRequiredNullable public var freelistBytes: Int?
    @GoatCoreRequiredNullable public var freelistRatio: Double?
    public let retentionFloor: Int
    public let checkpointSequence: Int
    public let compaction: GoatCoreLegacyMemoryCompactionStatus
    public let ftsAdmission: GoatCoreLegacyMemoryFtsAdmissionStatus
    public let growth: GoatCoreLegacyMemoryStorageGrowth
    public let warnings: [String]
}
public struct GoatCoreLegacyMemoryGenerationHold: Codable, Equatable, Sendable {
    public let reason: String
    public let since: String
    public let nextAttemptAt: String
}
public struct GoatCoreLegacyMemorySyncStatus: Codable, Equatable, Sendable {
    @GoatCoreRequiredNullable public var memorySpaceId: String?
    public let retainedLocalSpaceId: String?
    public let retainedLocalSpaceIdPresent: Bool
    public let state: String
    public let pendingSync: Int
    public let quarantined: Int
    public let parked: Int
    @GoatCoreRequiredNullable public var lastSuccessfulSyncAtUtc: String?
    public let lastHubSequence: Int
    public let failureCode: String?
    public let storage: GoatCoreLegacyMemoryStorageStatus
    public let processing: GoatCoreLegacyMemoryProcessingStatus
    public let generationHold: GoatCoreLegacyMemoryGenerationHold?
    private enum CodingKeys: String, CodingKey {
        case memorySpaceId, retainedLocalSpaceId, state, pendingSync, quarantined, parked, lastSuccessfulSyncAtUtc
        case lastHubSequence, failureCode, storage, processing, generationHold
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        _memorySpaceId = try container.decode(GoatCoreRequiredNullable<String>.self, forKey: .memorySpaceId)
        retainedLocalSpaceIdPresent = container.contains(.retainedLocalSpaceId)
        if retainedLocalSpaceIdPresent { retainedLocalSpaceId = try container.decode(String?.self, forKey: .retainedLocalSpaceId) } else { retainedLocalSpaceId = nil }
        state = try container.decode(String.self, forKey: .state)
        pendingSync = try container.decode(Int.self, forKey: .pendingSync)
        quarantined = try container.decode(Int.self, forKey: .quarantined)
        parked = try container.decode(Int.self, forKey: .parked)
        _lastSuccessfulSyncAtUtc = try container.decode(GoatCoreRequiredNullable<String>.self, forKey: .lastSuccessfulSyncAtUtc)
        lastHubSequence = try container.decode(Int.self, forKey: .lastHubSequence)
        failureCode = try container.decodeIfPresent(String.self, forKey: .failureCode)
        storage = try container.decode(GoatCoreLegacyMemoryStorageStatus.self, forKey: .storage)
        processing = try container.decode(GoatCoreLegacyMemoryProcessingStatus.self, forKey: .processing)
        generationHold = try container.decodeIfPresent(GoatCoreLegacyMemoryGenerationHold.self, forKey: .generationHold)
        guard ["disabled", "bootstrapping", "online", "offline", "error"].contains(state),
              pendingSync >= 0, quarantined >= 0, parked >= 0, lastHubSequence >= 0,
              lastHubSequence == processing.lastReceivedHubSequence else {
            throw DecodingError.dataCorruptedError(forKey: .state, in: container, debugDescription: "Invalid memory sync status")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId)
        if retainedLocalSpaceIdPresent { try container.encode(retainedLocalSpaceId, forKey: .retainedLocalSpaceId) }
        try container.encode(state, forKey: .state); try container.encode(pendingSync, forKey: .pendingSync)
        try container.encode(quarantined, forKey: .quarantined); try container.encode(parked, forKey: .parked)
        try container.encode(lastSuccessfulSyncAtUtc, forKey: .lastSuccessfulSyncAtUtc)
        try container.encode(lastHubSequence, forKey: .lastHubSequence); try container.encodeIfPresent(failureCode, forKey: .failureCode)
        try container.encode(storage, forKey: .storage); try container.encode(processing, forKey: .processing)
        try container.encodeIfPresent(generationHold, forKey: .generationHold)
    }
}
public struct GoatCoreLegacyMemorySyncStatusInput: Codable, Equatable, Sendable {
    public let includeRetainedLocalSpaceId: Bool
    public let includeGenerationHold: Bool
    public init(includeRetainedLocalSpaceId: Bool = false, includeGenerationHold: Bool = false) {
        self.includeRetainedLocalSpaceId = includeRetainedLocalSpaceId; self.includeGenerationHold = includeGenerationHold
    }
    private enum CodingKeys: String, CodingKey { case includeRetainedLocalSpaceId, includeGenerationHold }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let retained: Bool?
        let hold: Bool?
        if container.contains(.includeRetainedLocalSpaceId) { retained = try container.decode(Bool.self, forKey: .includeRetainedLocalSpaceId) } else { retained = nil }
        if container.contains(.includeGenerationHold) { hold = try container.decode(Bool.self, forKey: .includeGenerationHold) } else { hold = nil }
        guard retained != false, hold != false else {
            throw DecodingError.dataCorruptedError(forKey: .includeRetainedLocalSpaceId, in: container, debugDescription: "Memory opt-ins must be true when present")
        }
        includeRetainedLocalSpaceId = retained == true; includeGenerationHold = hold == true
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        if includeRetainedLocalSpaceId { try container.encode(true, forKey: .includeRetainedLocalSpaceId) }
        if includeGenerationHold { try container.encode(true, forKey: .includeGenerationHold) }
    }
}
