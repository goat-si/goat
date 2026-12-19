import Foundation

/// Non-secret projection of the current environment session and transport. Consumers must discard
/// prior grants on stream failure or completion, matching the session failure gate.
/// packages/contracts/src/auth.ts:149-169; packages/client-runtime/src/state/commandPermissions.ts:20-58.
public struct GoatCoreLegacyMemoryAccessSnapshot: Codable, Equatable, Sendable {
    public let authenticated: Bool
    public let scopes: [String]?
    public let permissions: [String]?
    public let serverUpdateScope: String?
    public let proxiedByHub: Bool
    public let isGoat2Pen: Bool

    public init(authenticated: Bool, scopes: [String]? = nil, permissions: [String]? = nil,
                serverUpdateScope: String? = nil, proxiedByHub: Bool, isGoat2Pen: Bool) {
        self.authenticated = authenticated; self.scopes = scopes; self.permissions = permissions
        self.serverUpdateScope = serverUpdateScope; self.proxiedByHub = proxiedByHub; self.isGoat2Pen = isGoat2Pen
    }

    private enum CodingKeys: String, CodingKey { case authenticated, scopes, permissions, serverUpdateScope, proxiedByHub, isGoat2Pen }
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        authenticated = try container.decode(Bool.self, forKey: .authenticated)
        if container.contains(.scopes) { scopes = try container.decode([String].self, forKey: .scopes) } else { scopes = nil }
        if container.contains(.permissions) { permissions = try container.decode([String].self, forKey: .permissions) } else { permissions = nil }
        if container.contains(.serverUpdateScope) { serverUpdateScope = try container.decode(String.self, forKey: .serverUpdateScope) } else { serverUpdateScope = nil }
        proxiedByHub = try container.decode(Bool.self, forKey: .proxiedByHub)
        isGoat2Pen = try container.decode(Bool.self, forKey: .isGoat2Pen)
    }
}
