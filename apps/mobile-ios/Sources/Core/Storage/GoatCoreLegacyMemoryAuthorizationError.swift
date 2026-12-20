import Foundation

// packages/contracts/src/auth.ts:130-148,394-401.
public struct GoatCoreLegacyMemoryAuthorizationError: Error, Codable, Equatable, Sendable, LocalizedError, CustomStringConvertible, CustomDebugStringConvertible {
    public let message: String
    public let requiredScope: String
    public let requiredPermission: String?

    public init(message: String, requiredScope: String, requiredPermission: String? = nil) {
        self.message = message; self.requiredScope = requiredScope; self.requiredPermission = requiredPermission
    }
    public var errorDescription: String? { message }
    public var description: String { "Memory authorization denied" }
    public var debugDescription: String { description }

    private enum CodingKeys: String, CodingKey { case tag = "_tag", message, requiredScope, requiredPermission }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let tag = try container.decode(String.self, forKey: .tag)
        guard tag == "EnvironmentAuthorizationError" else {
            throw DecodingError.dataCorruptedError(forKey: .tag, in: container, debugDescription: "Invalid authorization error")
        }
        message = try container.decode(String.self, forKey: .message)
        requiredScope = try container.decode(String.self, forKey: .requiredScope)
        if container.contains(.requiredPermission) { requiredPermission = try container.decode(String.self, forKey: .requiredPermission) }
        else { requiredPermission = nil }
    }
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode("EnvironmentAuthorizationError", forKey: .tag)
        try container.encode(message, forKey: .message); try container.encode(requiredScope, forKey: .requiredScope)
        try container.encodeIfPresent(requiredPermission, forKey: .requiredPermission)
    }
}
