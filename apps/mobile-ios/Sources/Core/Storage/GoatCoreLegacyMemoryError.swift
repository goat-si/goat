import Foundation

// packages/contracts/src/memory.ts:193-233,824-875.
public struct GoatCoreLegacyMemoryError: Error, Codable, Equatable, Sendable, LocalizedError {
    public enum Tag: String, Codable, Sendable { case rpc = "MemoryRpcError", hub = "MemoryHubError" }
    public enum Code: String, Codable, Sendable {
        case unavailable, sourceUnavailable = "source_unavailable", notFound = "not_found", forgotten
        case revisionChanged = "revision_changed", operationIdReused = "operation_id_reused", missingParent = "missing_parent"
        case conflictChanged = "conflict_changed", leaseExpired = "lease_expired", fenced, claimBusy = "claim_busy"
        case invalidOutput = "invalid_output", generationFailed = "generation_failed", secretDetected = "secret_detected"
        case bootstrapRequired = "bootstrap_required", spaceMismatch = "space_mismatch", unsupportedProtocol = "unsupported_protocol"
        case invalidCursor = "invalid_cursor", cursorExpired = "cursor_expired", hubDisabled = "hub_disabled"
        case identityMismatch = "identity_mismatch", routeUnavailable = "route_unavailable", leaseRequired = "lease_required"
        case attemptExpired = "attempt_expired", unsupportedOperation = "unsupported_operation", payloadTooLarge = "payload_too_large"
        case generationInputTooLarge = "generation_input_too_large", storageFailed = "storage_failed", sourceInvalidated = "source_invalidated"
        case threadLineageIncomplete = "thread_lineage_incomplete", capacityExceeded = "capacity_exceeded", baseCompacted = "base_compacted"
        case revertExpired = "revert_expired", scannerPending = "scanner_pending", forgetPending = "forget_pending"
        case hubUpgradeRequired = "hub_upgrade_required", hubUnavailable = "hub_unavailable", moveReceiptMissing = "move_receipt_missing"
    }
    public enum Guidance: String, Codable, Sendable {
        case legacyLineage = "This conversation has incomplete memory provenance and cannot save new memories. Start a new conversation to save this memory."
        case lineage = "This conversation's memory history is incomplete. Ask the person to say the exact words to remember, or they can accept your suggestion in Settings → Memory."
        case hubUpgrade = "Other machines in the memory hub need updating before this memory can be saved."
    }
    public let tag: Tag
    public let code: Code
    public let memoryId: String?
    public let operationId: String?
    public let capacity: GoatCoreLegacyMemoryCapacityExceeded?
    public let guidance: Guidance?
    public let upgradeRequiredMembers: [String]?

    public init(tag: Tag = .rpc, code: Code, memoryId: String? = nil, operationId: String? = nil,
                capacity: GoatCoreLegacyMemoryCapacityExceeded? = nil, guidance: Guidance? = nil,
                upgradeRequiredMembers: [String]? = nil) {
        self.tag = tag; self.code = code; self.memoryId = memoryId; self.operationId = operationId
        self.capacity = capacity; self.guidance = guidance; self.upgradeRequiredMembers = upgradeRequiredMembers
    }
    public var errorDescription: String? {
        guard let guidance = guidance ?? (code == .threadLineageIncomplete ? .legacyLineage : nil) else {
            return GoatL10n.sourceText("Memory request failed (\(code.rawValue)).")
        }
        return GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: guidance.rawValue))
    }
    private enum CodingKeys: String, CodingKey, CaseIterable { case tag = "_tag", code, memoryId, operationId, capacity, guidance, upgradeRequiredMembers }
    private struct AnyKey: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }
    private var valid: Bool {
        let members = upgradeRequiredMembers ?? []
        return ((code == .capacityExceeded) == (capacity != nil)) && members.count <= 128 && Set(members).count == members.count &&
            (capacity == nil || capacity?.isValid == true)
    }
    public init(from decoder: any Decoder) throws {
        let raw = try decoder.container(keyedBy: AnyKey.self)
        let allowed = Set(CodingKeys.allCases.map(\.rawValue))
        guard raw.allKeys.allSatisfy({ allowed.contains($0.stringValue) }) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown memory failure field"))
        }
        let container = try decoder.container(keyedBy: CodingKeys.self)
        tag = try container.decode(Tag.self, forKey: .tag); code = try container.decode(Code.self, forKey: .code)
        if container.contains(.memoryId) { memoryId = try container.decode(String.self, forKey: .memoryId) } else { memoryId = nil }
        if container.contains(.operationId) { operationId = try container.decode(String.self, forKey: .operationId) } else { operationId = nil }
        if container.contains(.capacity) { capacity = try container.decode(GoatCoreLegacyMemoryCapacityExceeded.self, forKey: .capacity) } else { capacity = nil }
        if container.contains(.guidance) { guidance = try container.decode(Guidance.self, forKey: .guidance) } else { guidance = nil }
        if container.contains(.upgradeRequiredMembers) { upgradeRequiredMembers = try container.decode([String].self, forKey: .upgradeRequiredMembers) } else { upgradeRequiredMembers = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .code, in: container, debugDescription: "Invalid memory failure details") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(code.rawValue, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory failure details")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(tag, forKey: .tag); try container.encode(code, forKey: .code)
        try container.encodeIfPresent(memoryId, forKey: .memoryId); try container.encodeIfPresent(operationId, forKey: .operationId)
        try container.encodeIfPresent(capacity, forKey: .capacity); try container.encodeIfPresent(guidance, forKey: .guidance)
        try container.encodeIfPresent(upgradeRequiredMembers, forKey: .upgradeRequiredMembers)
    }
}
