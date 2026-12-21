import Foundation

// packages/contracts/src/memory.ts:423-454,1307-1405,1422-1470,1648-1660.
public struct GoatCoreLegacyMemoryHistoryInput: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let memoryId: String
    public let limit: Int
    public let cursor: String?
    public let includeMarks: Bool?
    public let includeRefusedReverts: Bool?
    public let resolutionInputsFor: String?
    public init(memorySpaceId: String, memoryId: String, limit: Int, cursor: String? = nil, includeMarks: Bool? = nil,
                includeRefusedReverts: Bool? = nil, resolutionInputsFor: String? = nil) {
        self.memorySpaceId = memorySpaceId; self.memoryId = memoryId; self.limit = limit; self.cursor = cursor
        self.includeMarks = includeMarks; self.includeRefusedReverts = includeRefusedReverts; self.resolutionInputsFor = resolutionInputsFor
    }
}
public struct GoatCoreLegacyMemoryHistoryRevision: Codable, Equatable, Sendable {
    public let revision: GoatCoreLegacyMemoryRevision
    public let payload: GoatCoreLegacyMemoryPayload?
    public let marks: GoatCoreLegacyMemoryRevisionMarks?
    public init(revision: GoatCoreLegacyMemoryRevision, payload: GoatCoreLegacyMemoryPayload?, marks: GoatCoreLegacyMemoryRevisionMarks? = nil) {
        self.revision = revision; self.payload = payload; self.marks = marks
    }
    private enum CodingKeys: String, CodingKey { case revision, payload, marks }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        revision = try container.decode(GoatCoreLegacyMemoryRevision.self, forKey: .revision)
        payload = try container.decode(GoatCoreLegacyMemoryPayload?.self, forKey: .payload)
        marks = try container.decodeIfPresent(GoatCoreLegacyMemoryRevisionMarks.self, forKey: .marks)
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(revision, forKey: .revision); try container.encode(payload, forKey: .payload)
        try container.encodeIfPresent(marks, forKey: .marks)
    }
}
public struct GoatCoreLegacyMemoryResolution: Codable, Equatable, Sendable {
    public let resolutionId: String
    public let memorySpaceId: String
    public let memoryId: String
    public let inputRevisionIds: [String]
    public let inputPayloadRefs: [String]
    public let judgmentRef: String
    public let requestedModelSelection: GoatCoreLegacyMemoryModelSelection
    public let effectiveProvider: String
    public let effectiveModel: String
    public let resolvingEnvironmentId: String
    public let fencingToken: Int
    public let resultRevisionId: String
    public let appliedAtUtc: String
    public let revertDeadlineUtc: String
    public let revertsResolutionId: String?
}
public struct GoatCoreLegacyMemoryResolutionPayload: Codable, Equatable, Sendable {
    public let resolutionId: String
    public let judgment: String
}
public struct GoatCoreLegacyMemoryHistoryResolution: Codable, Equatable, Sendable {
    public let resolution: GoatCoreLegacyMemoryResolution
    public let payload: GoatCoreLegacyMemoryResolutionPayload?
    public init(resolution: GoatCoreLegacyMemoryResolution, payload: GoatCoreLegacyMemoryResolutionPayload?) {
        self.resolution = resolution; self.payload = payload
    }
    private enum CodingKeys: String, CodingKey { case resolution, payload }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        resolution = try container.decode(GoatCoreLegacyMemoryResolution.self, forKey: .resolution)
        payload = try container.decode(GoatCoreLegacyMemoryResolutionPayload?.self, forKey: .payload)
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(resolution, forKey: .resolution); try container.encode(payload, forKey: .payload)
    }
}
public struct GoatCoreLegacyMemoryReportDelivery: Codable, Equatable, Sendable {
    public let reportId: String
    public let operationId: String
    public let outcome: String
    public let resolvingEnvironmentId: String
    public let resolutionId: String?
    public let state: String
    public let failureCode: String?
    public let automaticAttempts: Int?
    public let reportThread: GoatCoreLegacyMemoryThreadRef?
    public let sequence: Int?
    private enum CodingKeys: String, CodingKey {
        case reportId, operationId, outcome, resolvingEnvironmentId, resolutionId, state, failureCode, automaticAttempts, reportThread, sequence
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        reportId = try container.decode(String.self, forKey: .reportId); operationId = try container.decode(String.self, forKey: .operationId)
        outcome = try container.decode(String.self, forKey: .outcome); resolvingEnvironmentId = try container.decode(String.self, forKey: .resolvingEnvironmentId)
        resolutionId = try container.decode(String?.self, forKey: .resolutionId); state = try container.decode(String.self, forKey: .state)
        failureCode = try container.decodeIfPresent(String.self, forKey: .failureCode)
        automaticAttempts = try container.decodeIfPresent(Int.self, forKey: .automaticAttempts)
        reportThread = try container.decode(GoatCoreLegacyMemoryThreadRef?.self, forKey: .reportThread)
        sequence = try container.decode(Int?.self, forKey: .sequence)
        let delivered = state == "delivered"
        guard ["pending", "delivered", "failed"].contains(state),
              ["resolved", "failed", "reverted"].contains(outcome),
              (delivered ? (reportThread != nil && sequence != nil) : (reportThread == nil && sequence == nil)),
              state != "failed" || failureCode != nil else {
            throw DecodingError.dataCorruptedError(forKey: .state, in: container, debugDescription: "Invalid memory report delivery")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(reportId, forKey: .reportId); try container.encode(operationId, forKey: .operationId)
        try container.encode(outcome, forKey: .outcome); try container.encode(resolvingEnvironmentId, forKey: .resolvingEnvironmentId)
        try container.encode(resolutionId, forKey: .resolutionId); try container.encode(state, forKey: .state)
        try container.encodeIfPresent(failureCode, forKey: .failureCode); try container.encodeIfPresent(automaticAttempts, forKey: .automaticAttempts)
        try container.encode(reportThread, forKey: .reportThread); try container.encode(sequence, forKey: .sequence)
    }
}
public struct GoatCoreLegacyMemoryRevertResult: Codable, Equatable, Sendable {
    public let operationId: String
    public let memoryId: String
    public let resolutionId: String
    public let revertDeadlineUtc: String
    public let status: String
    public let failureCode: String?
    public let receipt: GoatCoreLegacyMemoryMutationReceipt?
    public let localAvailability: GoatCoreLegacyMemoryAvailability?
    private enum CodingKeys: String, CodingKey { case operationId, memoryId, resolutionId, revertDeadlineUtc, status, failureCode, receipt, localAvailability }
    public init(operationId: String, memoryId: String, resolutionId: String, revertDeadlineUtc: String, status: String,
                failureCode: String? = nil, receipt: GoatCoreLegacyMemoryMutationReceipt? = nil,
                localAvailability: GoatCoreLegacyMemoryAvailability? = nil) {
        self.operationId = operationId; self.memoryId = memoryId; self.resolutionId = resolutionId
        self.revertDeadlineUtc = revertDeadlineUtc; self.status = status; self.failureCode = failureCode
        self.receipt = receipt; self.localAvailability = localAvailability
    }
    private var hasValidArm: Bool {
        switch status {
        case "refused": return failureCode != nil && receipt == nil && localAvailability == nil
        case "accepted": return failureCode == nil && receipt?.operationId == operationId && receipt?.memoryId == memoryId && receipt?.revisionId != nil && receipt?.pendingSync == false && receipt?.outcome == "accepted" && localAvailability != nil
        case "pending", "revision_changed", "forgotten", "revert_expired": return failureCode == nil && receipt == nil && localAvailability == nil
        default: return false
        }
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        operationId = try container.decode(String.self, forKey: .operationId); memoryId = try container.decode(String.self, forKey: .memoryId)
        resolutionId = try container.decode(String.self, forKey: .resolutionId); revertDeadlineUtc = try container.decode(String.self, forKey: .revertDeadlineUtc)
        status = try container.decode(String.self, forKey: .status); failureCode = try container.decodeIfPresent(String.self, forKey: .failureCode)
        receipt = try container.decodeIfPresent(GoatCoreLegacyMemoryMutationReceipt.self, forKey: .receipt)
        localAvailability = try container.decodeIfPresent(GoatCoreLegacyMemoryAvailability.self, forKey: .localAvailability)
        guard hasValidArm else { throw DecodingError.dataCorruptedError(forKey: .status, in: container, debugDescription: "Invalid revert result") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard hasValidArm else { throw EncodingError.invalidValue(status, .init(codingPath: encoder.codingPath, debugDescription: "Invalid revert result")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(operationId, forKey: .operationId); try container.encode(memoryId, forKey: .memoryId)
        try container.encode(resolutionId, forKey: .resolutionId); try container.encode(revertDeadlineUtc, forKey: .revertDeadlineUtc)
        try container.encode(status, forKey: .status); try container.encodeIfPresent(failureCode, forKey: .failureCode)
        try container.encodeIfPresent(receipt, forKey: .receipt); try container.encodeIfPresent(localAvailability, forKey: .localAvailability)
    }
}
public struct GoatCoreLegacyMemoryHistoryPage: Codable, Equatable, Sendable {
    public let memoryId: String
    public let revisions: [GoatCoreLegacyMemoryHistoryRevision]
    public let restorableRevisionIds: [String]?
    public let resolutions: [GoatCoreLegacyMemoryHistoryResolution]
    public let tombstone: GoatCoreLegacyMemoryTombstone?
    public let reports: [GoatCoreLegacyMemoryReportDelivery]
    public let revertResults: [GoatCoreLegacyMemoryRevertResult]
    public let localAvailability: GoatCoreLegacyMemoryAvailability
    public let nextCursor: String?
    public init(memoryId: String, revisions: [GoatCoreLegacyMemoryHistoryRevision], restorableRevisionIds: [String]? = nil,
                resolutions: [GoatCoreLegacyMemoryHistoryResolution], tombstone: GoatCoreLegacyMemoryTombstone?,
                reports: [GoatCoreLegacyMemoryReportDelivery], revertResults: [GoatCoreLegacyMemoryRevertResult],
                localAvailability: GoatCoreLegacyMemoryAvailability, nextCursor: String?) {
        self.memoryId = memoryId; self.revisions = revisions; self.restorableRevisionIds = restorableRevisionIds
        self.resolutions = resolutions; self.tombstone = tombstone; self.reports = reports; self.revertResults = revertResults
        self.localAvailability = localAvailability; self.nextCursor = nextCursor
    }
    private enum CodingKeys: String, CodingKey { case memoryId, revisions, restorableRevisionIds, resolutions, tombstone, reports, revertResults, localAvailability, nextCursor }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memoryId = try container.decode(String.self, forKey: .memoryId)
        revisions = try container.decode([GoatCoreLegacyMemoryHistoryRevision].self, forKey: .revisions)
        restorableRevisionIds = try container.decodeIfPresent([String].self, forKey: .restorableRevisionIds)
        resolutions = try container.decode([GoatCoreLegacyMemoryHistoryResolution].self, forKey: .resolutions)
        tombstone = try container.decode(GoatCoreLegacyMemoryTombstone?.self, forKey: .tombstone)
        reports = try container.decode([GoatCoreLegacyMemoryReportDelivery].self, forKey: .reports)
        revertResults = try container.decode([GoatCoreLegacyMemoryRevertResult].self, forKey: .revertResults)
        localAvailability = try container.decode(GoatCoreLegacyMemoryAvailability.self, forKey: .localAvailability)
        nextCursor = try container.decode(String?.self, forKey: .nextCursor)
        guard revisions.allSatisfy({ $0.revision.memoryId == memoryId }),
              resolutions.allSatisfy({ $0.resolution.memoryId == memoryId }),
              (tombstone == nil || tombstone?.memoryId == memoryId),
              revisions.count + resolutions.count + reports.count + revertResults.count + (tombstone == nil ? 0 : 1) <= 100,
              (restorableRevisionIds ?? []).allSatisfy({ id in revisions.contains { $0.revision.revisionId == id } }) else {
            throw DecodingError.dataCorruptedError(forKey: .memoryId, in: container, debugDescription: "Mismatched memory history")
        }
        if localAvailability.exposure != "visible" && (!(restorableRevisionIds ?? []).isEmpty || revisions.contains { $0.payload != nil } || resolutions.contains { $0.payload != nil }) {
            throw DecodingError.dataCorruptedError(forKey: .localAvailability, in: container, debugDescription: "Unavailable memory contains history bodies")
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard revisions.allSatisfy({ $0.revision.memoryId == memoryId }),
              resolutions.allSatisfy({ $0.resolution.memoryId == memoryId }),
              (tombstone == nil || tombstone?.memoryId == memoryId),
              revisions.count + resolutions.count + reports.count + revertResults.count + (tombstone == nil ? 0 : 1) <= 100,
              (restorableRevisionIds ?? []).allSatisfy({ id in revisions.contains { $0.revision.revisionId == id } }) else {
            throw EncodingError.invalidValue(memoryId, .init(codingPath: encoder.codingPath, debugDescription: "Mismatched memory history"))
        }
        guard localAvailability.exposure == "visible" || ((restorableRevisionIds ?? []).isEmpty &&
            revisions.allSatisfy({ $0.payload == nil }) && resolutions.allSatisfy({ $0.payload == nil })) else {
            throw EncodingError.invalidValue(localAvailability.exposure,
                .init(codingPath: encoder.codingPath, debugDescription: "Unavailable memory contains history bodies"))
        }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memoryId, forKey: .memoryId); try container.encode(revisions, forKey: .revisions)
        try container.encodeIfPresent(restorableRevisionIds, forKey: .restorableRevisionIds); try container.encode(resolutions, forKey: .resolutions)
        try container.encode(tombstone, forKey: .tombstone); try container.encode(reports, forKey: .reports)
        try container.encode(revertResults, forKey: .revertResults); try container.encode(localAvailability, forKey: .localAvailability)
        try container.encode(nextCursor, forKey: .nextCursor)
    }
}
