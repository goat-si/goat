import Foundation

// packages/contracts/src/memory.ts:1716-1837.
struct GoatCoreLegacyMemoryOwnerPair: Hashable, Sendable {
    let memorySpaceId: String
    let ownerEnvironmentId: String
    let requesterEnvironmentId: String
    var valid: Bool {
        GoatCoreMemoryWireValidation.isMemoryID(memorySpaceId) &&
            GoatCoreMemoryWireValidation.isEnvironmentID(ownerEnvironmentId) &&
            GoatCoreMemoryWireValidation.isEnvironmentID(requesterEnvironmentId)
    }
}
public struct GoatCoreLegacyMemoryOwnerRevokeAck: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let ownerEnvironmentId: String
    public let requesterEnvironmentId: String
    public let removalEpoch: Int
    public let revokedThroughEpoch: Int
    public init(memorySpaceId: String, ownerEnvironmentId: String, requesterEnvironmentId: String, removalEpoch: Int, revokedThroughEpoch: Int) {
        self.memorySpaceId = memorySpaceId; self.ownerEnvironmentId = ownerEnvironmentId; self.requesterEnvironmentId = requesterEnvironmentId
        self.removalEpoch = removalEpoch; self.revokedThroughEpoch = revokedThroughEpoch
    }
    var pair: GoatCoreLegacyMemoryOwnerPair { .init(memorySpaceId: memorySpaceId, ownerEnvironmentId: ownerEnvironmentId, requesterEnvironmentId: requesterEnvironmentId) }
    var valid: Bool { pair.valid && removalEpoch >= 0 && revokedThroughEpoch >= removalEpoch }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, ownerEnvironmentId, requesterEnvironmentId, removalEpoch, revokedThroughEpoch }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try c.decode(String.self, forKey: .memorySpaceId)
        ownerEnvironmentId = try c.decode(String.self, forKey: .ownerEnvironmentId)
        requesterEnvironmentId = try c.decode(String.self, forKey: .requesterEnvironmentId)
        removalEpoch = try c.decode(Int.self, forKey: .removalEpoch)
        revokedThroughEpoch = try c.decode(Int.self, forKey: .revokedThroughEpoch)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .revokedThroughEpoch, in: c, debugDescription: "Invalid owner revocation acknowledgement") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(revokedThroughEpoch, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner revocation acknowledgement")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(memorySpaceId, forKey: .memorySpaceId); try c.encode(ownerEnvironmentId, forKey: .ownerEnvironmentId)
        try c.encode(requesterEnvironmentId, forKey: .requesterEnvironmentId); try c.encode(removalEpoch, forKey: .removalEpoch)
        try c.encode(revokedThroughEpoch, forKey: .revokedThroughEpoch)
    }
}
public struct GoatCoreLegacyMemoryOwnerRemoval: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let ownerEnvironmentId: String
    public let requesterEnvironmentId: String
    public let removalEpoch: Int
    public let state: String
    public let ack: GoatCoreLegacyMemoryOwnerRevokeAck?
    public init(memorySpaceId: String, ownerEnvironmentId: String, requesterEnvironmentId: String, removalEpoch: Int,
                state: String, ack: GoatCoreLegacyMemoryOwnerRevokeAck? = nil) {
        self.memorySpaceId = memorySpaceId; self.ownerEnvironmentId = ownerEnvironmentId; self.requesterEnvironmentId = requesterEnvironmentId
        self.removalEpoch = removalEpoch; self.state = state; self.ack = ack
    }
    var pair: GoatCoreLegacyMemoryOwnerPair { .init(memorySpaceId: memorySpaceId, ownerEnvironmentId: ownerEnvironmentId, requesterEnvironmentId: requesterEnvironmentId) }
    var valid: Bool {
        guard pair.valid, removalEpoch >= 0 else { return false }
        if state == "pending" { return ack == nil }
        guard state == "acknowledged", let ack else { return false }
        return ack.valid && ack.pair == pair && ack.removalEpoch == removalEpoch
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, ownerEnvironmentId, requesterEnvironmentId, removalEpoch, state, ack }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        ownerEnvironmentId = try container.decode(String.self, forKey: .ownerEnvironmentId)
        requesterEnvironmentId = try container.decode(String.self, forKey: .requesterEnvironmentId)
        removalEpoch = try container.decode(Int.self, forKey: .removalEpoch); state = try container.decode(String.self, forKey: .state)
        if container.contains(.ack) { ack = try container.decode(GoatCoreLegacyMemoryOwnerRevokeAck.self, forKey: .ack) } else { ack = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .state, in: container, debugDescription: "Invalid owner removal") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(state, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner removal")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId); try container.encode(ownerEnvironmentId, forKey: .ownerEnvironmentId)
        try container.encode(requesterEnvironmentId, forKey: .requesterEnvironmentId); try container.encode(removalEpoch, forKey: .removalEpoch)
        try container.encode(state, forKey: .state); try container.encodeIfPresent(ack, forKey: .ack)
    }
}
public struct GoatCoreLegacyMemoryOwnerEnrollment: Codable, Equatable, Sendable {
    public let memorySpaceId: String
    public let ownerEnvironmentId: String
    public let requesterEnvironmentId: String
    public let ownerPolicyEpoch: Int
    public let state: String
    public let removalEpoch: Int?
    public init(memorySpaceId: String, ownerEnvironmentId: String, requesterEnvironmentId: String, ownerPolicyEpoch: Int,
                state: String, removalEpoch: Int? = nil) {
        self.memorySpaceId = memorySpaceId; self.ownerEnvironmentId = ownerEnvironmentId; self.requesterEnvironmentId = requesterEnvironmentId
        self.ownerPolicyEpoch = ownerPolicyEpoch; self.state = state; self.removalEpoch = removalEpoch
    }
    var pair: GoatCoreLegacyMemoryOwnerPair { .init(memorySpaceId: memorySpaceId, ownerEnvironmentId: ownerEnvironmentId, requesterEnvironmentId: requesterEnvironmentId) }
    var valid: Bool {
        guard pair.valid, ownerPolicyEpoch >= 0 else { return false }
        if state == "active" { return removalEpoch == nil }
        guard state == "pending", let removalEpoch else { return false }
        return removalEpoch >= 0 && ownerPolicyEpoch > removalEpoch
    }
    private enum CodingKeys: String, CodingKey { case memorySpaceId, ownerEnvironmentId, requesterEnvironmentId, ownerPolicyEpoch, state, removalEpoch }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        memorySpaceId = try container.decode(String.self, forKey: .memorySpaceId)
        ownerEnvironmentId = try container.decode(String.self, forKey: .ownerEnvironmentId)
        requesterEnvironmentId = try container.decode(String.self, forKey: .requesterEnvironmentId)
        ownerPolicyEpoch = try container.decode(Int.self, forKey: .ownerPolicyEpoch); state = try container.decode(String.self, forKey: .state)
        if container.contains(.removalEpoch) { removalEpoch = try container.decode(Int.self, forKey: .removalEpoch) } else { removalEpoch = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .state, in: container, debugDescription: "Invalid owner enrollment") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(state, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner enrollment")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(memorySpaceId, forKey: .memorySpaceId); try container.encode(ownerEnvironmentId, forKey: .ownerEnvironmentId)
        try container.encode(requesterEnvironmentId, forKey: .requesterEnvironmentId); try container.encode(ownerPolicyEpoch, forKey: .ownerPolicyEpoch)
        try container.encode(state, forKey: .state); try container.encodeIfPresent(removalEpoch, forKey: .removalEpoch)
    }
}
public struct GoatCoreLegacyMemoryOwnerPolicy: Codable, Equatable, Sendable {
    public let allowedRequesterEnvironmentIds: [String]
    public let ownerPolicyEpoch: Int
    public let removals: [GoatCoreLegacyMemoryOwnerRemoval]
    public let enrollments: [GoatCoreLegacyMemoryOwnerEnrollment]
    public init(allowedRequesterEnvironmentIds: [String], ownerPolicyEpoch: Int,
                removals: [GoatCoreLegacyMemoryOwnerRemoval], enrollments: [GoatCoreLegacyMemoryOwnerEnrollment]) {
        self.allowedRequesterEnvironmentIds = allowedRequesterEnvironmentIds; self.ownerPolicyEpoch = ownerPolicyEpoch
        self.removals = removals; self.enrollments = enrollments
    }
    var valid: Bool {
        guard ownerPolicyEpoch >= 0, allowedRequesterEnvironmentIds.count <= 128, removals.count <= 128, enrollments.count <= 128,
              Set(allowedRequesterEnvironmentIds).count == allowedRequesterEnvironmentIds.count,
              Set(removals.map(\.pair)).count == removals.count, Set(enrollments.map(\.pair)).count == enrollments.count,
              removals.allSatisfy({ $0.valid && $0.removalEpoch <= ownerPolicyEpoch }),
              enrollments.allSatisfy({ $0.valid && $0.ownerPolicyEpoch <= ownerPolicyEpoch }),
              Set(allowedRequesterEnvironmentIds) == Set(enrollments.filter { $0.state == "active" }.map(\.requesterEnvironmentId)) else { return false }
        return enrollments.allSatisfy { enrollment in
            let removal = removals.first { $0.pair == enrollment.pair }
            if enrollment.state == "pending" { return removal?.state == "pending" && removal?.removalEpoch == enrollment.removalEpoch }
            guard let removal else { return true }
            return removal.state == "acknowledged" && enrollment.ownerPolicyEpoch > (removal.ack?.revokedThroughEpoch ?? Int.max)
        }
    }
    private enum CodingKeys: String, CodingKey { case allowedRequesterEnvironmentIds, ownerPolicyEpoch, removals, enrollments }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        allowedRequesterEnvironmentIds = try container.decode([String].self, forKey: .allowedRequesterEnvironmentIds)
        ownerPolicyEpoch = try container.decode(Int.self, forKey: .ownerPolicyEpoch)
        removals = try container.decode([GoatCoreLegacyMemoryOwnerRemoval].self, forKey: .removals)
        enrollments = try container.decode([GoatCoreLegacyMemoryOwnerEnrollment].self, forKey: .enrollments)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .ownerPolicyEpoch, in: container, debugDescription: "Invalid owner policy") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(ownerPolicyEpoch, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner policy")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(allowedRequesterEnvironmentIds, forKey: .allowedRequesterEnvironmentIds)
        try container.encode(ownerPolicyEpoch, forKey: .ownerPolicyEpoch); try container.encode(removals, forKey: .removals)
        try container.encode(enrollments, forKey: .enrollments)
    }
}
public struct GoatCoreLegacyMemoryOwnerPolicyView: Codable, Equatable, Sendable {
    public let policy: GoatCoreLegacyMemoryOwnerPolicy
    public let version: Int
    public let revocationPropagation: String
    public init(policy: GoatCoreLegacyMemoryOwnerPolicy, version: Int, revocationPropagation: String) {
        self.policy = policy; self.version = version; self.revocationPropagation = revocationPropagation
    }
    private enum CodingKeys: String, CodingKey { case policy, version, revocationPropagation }
    private var valid: Bool {
        version >= 0 && policy.valid && ["pending", "acknowledged"].contains(revocationPropagation) &&
        ((revocationPropagation == "pending") == policy.removals.contains { $0.state == "pending" })
    }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        policy = try container.decode(GoatCoreLegacyMemoryOwnerPolicy.self, forKey: .policy)
        version = try container.decode(Int.self, forKey: .version)
        revocationPropagation = try container.decode(String.self, forKey: .revocationPropagation)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .revocationPropagation, in: container, debugDescription: "Invalid owner policy view") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(revocationPropagation, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner policy view")) }
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(policy, forKey: .policy); try container.encode(version, forKey: .version)
        try container.encode(revocationPropagation, forKey: .revocationPropagation)
    }
}
public struct GoatCoreLegacyMemoryOwnerPolicyUpdateInput: Codable, Equatable, Sendable {
    public let requestId: String
    public let expectedVersion: Int
    public let allowedRequesterEnvironmentIds: [String]
    public init(requestId: String, expectedVersion: Int, allowedRequesterEnvironmentIds: [String]) {
        self.requestId = requestId; self.expectedVersion = expectedVersion; self.allowedRequesterEnvironmentIds = allowedRequesterEnvironmentIds
    }
    var valid: Bool {
        return GoatCoreMemoryWireValidation.isMemoryID(requestId) && expectedVersion >= 0 &&
            allowedRequesterEnvironmentIds.count <= 128 && Set(allowedRequesterEnvironmentIds.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }).count == allowedRequesterEnvironmentIds.count &&
            allowedRequesterEnvironmentIds.allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }
    private enum CodingKeys: String, CodingKey { case requestId, expectedVersion, allowedRequesterEnvironmentIds }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        requestId = try c.decode(String.self, forKey: .requestId); expectedVersion = try c.decode(Int.self, forKey: .expectedVersion)
        allowedRequesterEnvironmentIds = try c.decode([String].self, forKey: .allowedRequesterEnvironmentIds)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .requestId, in: c, debugDescription: "Invalid owner policy update") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(requestId, .init(codingPath: encoder.codingPath, debugDescription: "Invalid owner policy update")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(requestId, forKey: .requestId); try c.encode(expectedVersion, forKey: .expectedVersion)
        try c.encode(allowedRequesterEnvironmentIds, forKey: .allowedRequesterEnvironmentIds)
    }
}
