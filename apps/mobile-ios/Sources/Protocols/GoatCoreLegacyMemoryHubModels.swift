import Foundation

// packages/contracts/src/memory.ts:1192-1224,1875-1903.
enum GoatCoreLegacyMemoryHubWire {
    private struct AnyKey: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }
    static func rejectUnknown(_ decoder: any Decoder, allowed: Set<String>) throws {
        let raw = try decoder.container(keyedBy: AnyKey.self)
        guard raw.allKeys.allSatisfy({ allowed.contains($0.stringValue) }) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unknown hub field"))
        }
    }
}
public enum GoatCoreLegacyMemoryHubSettings: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    case disabled
    case hub(memorySpaceId: String?)
    case member(hubEnvironmentId: String, endpoint: String, secretName: String, memorySpaceId: String?)
    public var description: String { "Memory hub settings" }
    public var debugDescription: String { description }
    static func validEndpoint(_ value: String) -> Bool {
        guard let url = URLComponents(string: value), let scheme = url.scheme?.lowercased(), let host = url.host?.lowercased(),
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty || url.path == "/", url.port.map({ (0...65535).contains($0) }) ?? true else { return false }
        return scheme == "https" || (scheme == "http" && ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host))
    }
    var valid: Bool {
        switch self {
        case .disabled: return true
        case .hub(let space): return space.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true
        case .member(let hub, let endpoint, let name, let space):
            return GoatCoreMemoryWireValidation.isEnvironmentID(hub) && Self.validEndpoint(endpoint) &&
                name.count <= 1024 && name.range(of: "^[a-z0-9-]+$", options: .regularExpression) != nil &&
                (space.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true)
        }
    }
    private enum Keys: String, CodingKey { case mode, memorySpaceId, hubEnvironmentId, endpoint, secretName }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .mode) {
        case "disabled":
            try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["mode"])
            self = .disabled
        case "hub":
            try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["mode", "memorySpaceId"])
            self = .hub(memorySpaceId: try c.decode(String?.self, forKey: .memorySpaceId))
        case "member":
            try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["mode", "hubEnvironmentId", "endpoint", "secretName", "memorySpaceId"])
            self = .member(hubEnvironmentId: try c.decode(String.self, forKey: .hubEnvironmentId),
            endpoint: try c.decode(String.self, forKey: .endpoint), secretName: try c.decode(String.self, forKey: .secretName),
            memorySpaceId: try c.decode(String?.self, forKey: .memorySpaceId))
        default: throw DecodingError.dataCorruptedError(forKey: .mode, in: c, debugDescription: "Unknown hub mode")
        }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .mode, in: c, debugDescription: "Invalid hub settings") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid hub settings")) }
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .disabled: try c.encode("disabled", forKey: .mode)
        case .hub(let space): try c.encode("hub", forKey: .mode); try c.encode(space, forKey: .memorySpaceId)
        case .member(let hub, let endpoint, let name, let space):
            try c.encode("member", forKey: .mode); try c.encode(hub, forKey: .hubEnvironmentId)
            try c.encode(endpoint, forKey: .endpoint); try c.encode(name, forKey: .secretName); try c.encode(space, forKey: .memorySpaceId)
        }
    }
}
public struct GoatCoreLegacyMemoryHubMember: Codable, Equatable, Sendable {
    public enum Status: String, Codable, Sendable { case pendingAck = "pending_ack", active }
    public let environmentId: String
    public let credentialVersion: Int
    public let status: Status
    public let joinedAt: Int64?
    public init(environmentId: String, credentialVersion: Int, status: Status, joinedAt: Int64?) {
        self.environmentId = environmentId; self.credentialVersion = credentialVersion; self.status = status; self.joinedAt = joinedAt
    }
    var valid: Bool { GoatCoreMemoryWireValidation.isEnvironmentID(environmentId) && credentialVersion > 0 && (joinedAt.map { $0 >= 0 } ?? true) }
    private enum Keys: String, CodingKey { case environmentId, credentialVersion, status, joinedAt }
    public init(from decoder: any Decoder) throws {
        try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["environmentId", "credentialVersion", "status", "joinedAt"])
        let c = try decoder.container(keyedBy: Keys.self)
        environmentId = try c.decode(String.self, forKey: .environmentId); credentialVersion = try c.decode(Int.self, forKey: .credentialVersion)
        status = try c.decode(Status.self, forKey: .status); joinedAt = try c.decode(Int64?.self, forKey: .joinedAt)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .credentialVersion, in: c, debugDescription: "Invalid hub member") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(credentialVersion, .init(codingPath: encoder.codingPath, debugDescription: "Invalid hub member")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(environmentId, forKey: .environmentId); try c.encode(credentialVersion, forKey: .credentialVersion)
        try c.encode(status, forKey: .status); try c.encode(joinedAt, forKey: .joinedAt)
    }
}
public struct GoatCoreLegacyMemoryHubSettingsView: Codable, Equatable, Sendable {
    public let settings: GoatCoreLegacyMemoryHubSettings
    public let version: Int
    public let members: [GoatCoreLegacyMemoryHubMember]
    public init(settings: GoatCoreLegacyMemoryHubSettings, version: Int, members: [GoatCoreLegacyMemoryHubMember]) {
        self.settings = settings; self.version = version; self.members = members
    }
    var valid: Bool {
        guard settings.valid, version >= 0, members.count <= 128, members.allSatisfy(\.valid),
              Set(members.map(\.environmentId)).count == members.count else { return false }
        if case .hub(let space?) = settings { return !space.isEmpty }
        return members.isEmpty
    }
    private enum Keys: String, CodingKey { case settings, version, members }
    public init(from decoder: any Decoder) throws {
        try GoatCoreLegacyMemoryHubWire.rejectUnknown(decoder, allowed: ["settings", "version", "members"])
        let c = try decoder.container(keyedBy: Keys.self)
        settings = try c.decode(GoatCoreLegacyMemoryHubSettings.self, forKey: .settings)
        version = try c.decode(Int.self, forKey: .version); members = try c.decode([GoatCoreLegacyMemoryHubMember].self, forKey: .members)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .members, in: c, debugDescription: "Invalid hub view") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(version, .init(codingPath: encoder.codingPath, debugDescription: "Invalid hub view")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(settings, forKey: .settings); try c.encode(version, forKey: .version); try c.encode(members, forKey: .members)
    }
}
