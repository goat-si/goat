import Foundation

// packages/contracts/src/memory.ts:2028-2078.
public struct GoatCoreLegacyMemoryImportError: Error, Codable, Equatable, Sendable, LocalizedError {
    public enum Issue: String, Codable, Sendable {
        case unsupportedFormat = "unsupported_format", sourceMissing = "source_missing", sourceUnreadable = "source_unreadable"
        case invalidUTF8 = "invalid_utf8", pathRejected = "path_rejected", limitExceeded = "limit_exceeded"
        case sourceChanged = "source_changed", scopeUnmapped = "scope_unmapped", mappingChanged = "mapping_changed"
        case bootstrapRequired = "bootstrap_required", secretDetected = "secret_detected", storageFailed = "storage_failed"
        case operationIdReused = "operation_id_reused", capacityExceeded = "capacity_exceeded"
    }
    public let issue: Issue
    public let operationId: String?
    public let capacity: GoatCoreLegacyMemoryCapacityExceeded?
    public init(issue: Issue, operationId: String? = nil, capacity: GoatCoreLegacyMemoryCapacityExceeded? = nil) {
        self.issue = issue; self.operationId = operationId; self.capacity = capacity
    }
    public var errorDescription: String? { "Memory import failed (\(issue.rawValue))." }
    private enum CodingKeys: String, CodingKey { case tag = "_tag", issue, operationId, capacity }
    private var valid: Bool {
        (issue == .capacityExceeded) == (capacity != nil) && (capacity == nil || capacity?.isValid == true) &&
            (operationId == nil || operationId.map(GoatCoreMemoryWireValidation.isMemoryID) == true)
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        guard try c.decode(String.self, forKey: .tag) == "MemoryImportRpcError" else {
            throw DecodingError.dataCorruptedError(forKey: .tag, in: c, debugDescription: "Invalid import error tag")
        }
        issue = try c.decode(Issue.self, forKey: .issue)
        if c.contains(.operationId) { operationId = try c.decode(String.self, forKey: .operationId) } else { operationId = nil }
        if c.contains(.capacity) { capacity = try c.decode(GoatCoreLegacyMemoryCapacityExceeded.self, forKey: .capacity) } else { capacity = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .issue, in: c, debugDescription: "Invalid import error") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(issue, .init(codingPath: encoder.codingPath, debugDescription: "Invalid import error")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode("MemoryImportRpcError", forKey: .tag); try c.encode(issue, forKey: .issue)
        try c.encodeIfPresent(operationId, forKey: .operationId); try c.encodeIfPresent(capacity, forKey: .capacity)
    }
}
