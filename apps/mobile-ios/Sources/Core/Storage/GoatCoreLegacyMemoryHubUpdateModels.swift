import Foundation

// packages/contracts/src/memory.ts:1910-1969.
public struct GoatCoreLegacyMemoryHubCredential: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let requestId: String
    public let environmentId: String
    public let memorySpaceId: String
    public let credentialVersion: Int
    public let credential: String
    public init(requestId: String, environmentId: String, memorySpaceId: String, credentialVersion: Int, credential: String) {
        self.requestId = requestId; self.environmentId = environmentId; self.memorySpaceId = memorySpaceId
        self.credentialVersion = credentialVersion; self.credential = credential
    }
    public var description: String { "Memory hub credential (redacted)" }
    public var debugDescription: String { description }
    static func validCredential(_ value: String) -> Bool {
        value.utf8.count == 43 && value.range(of: "^[A-Za-z0-9_-]{43}$", options: .regularExpression) != nil
    }
    var valid: Bool {
        GoatCoreMemoryWireValidation.isMemoryID(requestId) && GoatCoreMemoryWireValidation.isMemoryID(memorySpaceId) &&
            GoatCoreMemoryWireValidation.isEnvironmentID(environmentId) && credentialVersion > 0 && Self.validCredential(credential)
    }
    private enum Keys: String, CodingKey { case requestId, environmentId, memorySpaceId, credentialVersion, credential }
    public init(from decoder: any Decoder) throws {
        try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["requestId", "environmentId", "memorySpaceId", "credentialVersion", "credential"])
        let c = try decoder.container(keyedBy: Keys.self)
        requestId = try c.decode(String.self, forKey: .requestId); environmentId = try c.decode(String.self, forKey: .environmentId)
        memorySpaceId = try c.decode(String.self, forKey: .memorySpaceId); credentialVersion = try c.decode(Int.self, forKey: .credentialVersion)
        credential = try c.decode(String.self, forKey: .credential)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .credential, in: c, debugDescription: "Invalid hub credential") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid hub credential")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(requestId, forKey: .requestId); try c.encode(environmentId, forKey: .environmentId)
        try c.encode(memorySpaceId, forKey: .memorySpaceId); try c.encode(credentialVersion, forKey: .credentialVersion)
        try c.encode(credential, forKey: .credential)
    }
}
public struct GoatCoreLegacyMemoryHubUpdateInput: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public enum Action: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
        case configure(GoatCoreLegacyMemoryHubSettings)
        case provisionMember(environmentId: String)
        case rotateMemberCredential(environmentId: String)
        case revokeMember(environmentId: String)
        case installCredential(hubEnvironmentId: String, endpoint: String, memorySpaceId: String, credential: String)
        case acknowledgeCredential(credentialRequestId: String)
        public var description: String { "Memory hub update action (details redacted)" }
        public var debugDescription: String { description }
    }
    public let requestId: String
    public let expectedVersion: Int
    public let action: Action
    public init(requestId: String, expectedVersion: Int, action: Action) {
        self.requestId = requestId; self.expectedVersion = expectedVersion; self.action = action
    }
    public var description: String { "Memory hub update (details redacted)" }
    public var debugDescription: String { description }
    var valid: Bool {
        guard GoatCoreMemoryWireValidation.isMemoryID(requestId), expectedVersion >= 0 else { return false }
        switch action {
        case .configure(let settings): return settings.valid
        case .provisionMember(let id), .rotateMemberCredential(let id), .revokeMember(let id): return GoatCoreMemoryWireValidation.isEnvironmentID(id)
        case .installCredential(let hub, let endpoint, let space, let credential):
            return GoatCoreMemoryWireValidation.isEnvironmentID(hub) && GoatCoreLegacyMemoryHubSettings.validEndpoint(endpoint) &&
                GoatCoreMemoryWireValidation.isMemoryID(space) && GoatCoreLegacyMemoryHubCredential.validCredential(credential)
        case .acknowledgeCredential(let id): return GoatCoreMemoryWireValidation.isMemoryID(id)
        }
    }
    private enum Keys: String, CodingKey { case requestId, expectedVersion, action, settings, environmentId, hubEnvironmentId, endpoint, memorySpaceId, credential, credentialRequestId }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        requestId = try c.decode(String.self, forKey: .requestId); expectedVersion = try c.decode(Int.self, forKey: .expectedVersion)
        let kind = try c.decode(String.self, forKey: .action)
        var allowed: Set<String> = ["requestId", "expectedVersion", "action"]
        switch kind {
        case "configure": allowed.insert("settings")
        case "provisionMember", "rotateMemberCredential", "revokeMember": allowed.insert("environmentId")
        case "installCredential": allowed.formUnion(["hubEnvironmentId", "endpoint", "memorySpaceId", "credential"])
        case "acknowledgeCredential": allowed.insert("credentialRequestId")
        default: break
        }
        try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: allowed)
        switch kind {
        case "configure": action = .configure(try c.decode(GoatCoreLegacyMemoryHubSettings.self, forKey: .settings))
        case "provisionMember": action = .provisionMember(environmentId: try c.decode(String.self, forKey: .environmentId))
        case "rotateMemberCredential": action = .rotateMemberCredential(environmentId: try c.decode(String.self, forKey: .environmentId))
        case "revokeMember": action = .revokeMember(environmentId: try c.decode(String.self, forKey: .environmentId))
        case "installCredential": action = .installCredential(hubEnvironmentId: try c.decode(String.self, forKey: .hubEnvironmentId),
            endpoint: try c.decode(String.self, forKey: .endpoint), memorySpaceId: try c.decode(String.self, forKey: .memorySpaceId),
            credential: try c.decode(String.self, forKey: .credential))
        case "acknowledgeCredential": action = .acknowledgeCredential(credentialRequestId: try c.decode(String.self, forKey: .credentialRequestId))
        default: throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Unknown hub update")
        }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Invalid hub update") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid hub update")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(requestId, forKey: .requestId); try c.encode(expectedVersion, forKey: .expectedVersion)
        switch action {
        case .configure(let settings): try c.encode("configure", forKey: .action); try c.encode(settings, forKey: .settings)
        case .provisionMember(let id): try c.encode("provisionMember", forKey: .action); try c.encode(id, forKey: .environmentId)
        case .rotateMemberCredential(let id): try c.encode("rotateMemberCredential", forKey: .action); try c.encode(id, forKey: .environmentId)
        case .revokeMember(let id): try c.encode("revokeMember", forKey: .action); try c.encode(id, forKey: .environmentId)
        case .installCredential(let hub, let endpoint, let space, let credential):
            try c.encode("installCredential", forKey: .action); try c.encode(hub, forKey: .hubEnvironmentId)
            try c.encode(endpoint, forKey: .endpoint); try c.encode(space, forKey: .memorySpaceId); try c.encode(credential, forKey: .credential)
        case .acknowledgeCredential(let id): try c.encode("acknowledgeCredential", forKey: .action); try c.encode(id, forKey: .credentialRequestId)
        }
    }
}
public struct GoatCoreLegacyMemoryHubUpdateResult: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let view: GoatCoreLegacyMemoryHubSettingsView
    public let credential: GoatCoreLegacyMemoryHubCredential?
    public init(view: GoatCoreLegacyMemoryHubSettingsView, credential: GoatCoreLegacyMemoryHubCredential?) { self.view = view; self.credential = credential }
    public var description: String { "Memory hub update result (credential redacted)" }
    public var debugDescription: String { description }
    private enum Keys: String, CodingKey { case view, credential }
    public init(from decoder: any Decoder) throws {
        try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["view", "credential"])
        let c = try decoder.container(keyedBy: Keys.self)
        view = try c.decode(GoatCoreLegacyMemoryHubSettingsView.self, forKey: .view)
        credential = try c.decode(GoatCoreLegacyMemoryHubCredential?.self, forKey: .credential)
    }
    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(view, forKey: .view); try c.encode(credential, forKey: .credential)
    }
}
