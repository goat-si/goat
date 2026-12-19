import Foundation

public enum GoatCoreLegacyMemoryOperation: Sendable {
    case read, write, readSource, administer, importProvider, compareImports, revert, mutateSuggestions

    fileprivate var requiredScopes: (String, [String]) {
        switch self {
        case .read: return ("memory:read", [])
        case .write: return ("memory:write", [])
        case .readSource: return ("memory:read", ["orchestration:read"])
        case .administer: return ("settings:write", [])
        case .importProvider: return ("memory:write", ["filesystem:read"])
        case .compareImports: return ("memory:read", ["memory:write", "filesystem:read"])
        case .revert, .mutateSuggestions: return ("memory:write", [])
        }
    }
    fileprivate var phoneLocalOnly: Bool {
        switch self {
        case .administer, .importProvider, .compareImports, .revert, .mutateSuggestions: return true
        case .read, .write, .readSource: return false
        }
    }
}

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

    /// A client visibility projection, not a replacement for host authorization.
    public func allows(_ operation: GoatCoreLegacyMemoryOperation) -> Bool {
        authorizationFailure(for: operation) == nil
    }

    /// Mirrors packages/client-runtime/src/state/commandPermissions.ts:65-110.
    public func authorizationFailure(for operation: GoatCoreLegacyMemoryOperation) -> GoatCoreLegacyMemoryAuthorizationError? {
        let (first, remaining) = operation.requiredScopes
        // These legacy RPCs are LocalUiOnly or desktop-only on GOAT 2 phone frames
        // (packages/client-runtime/src/goat2/phonePolicy.ts:84-90,130-139).
        if isGoat2Pen && operation.phoneLocalOnly {
            return authorizationError(permission: first, message: "This action is only available on the host desktop app.")
        }
        if proxiedByHub {
            return authorizationError(permission: "hub:proxy", message: "This action is not available through the hub.")
        }
        if let missing = ([first] + remaining).first(where: { !grants($0) }) {
            return authorizationError(permission: missing, message: "This connection requires \(missing).")
        }
        return nil
    }

    private func authorizationError(permission: String, message: String) -> GoatCoreLegacyMemoryAuthorizationError {
        let requiredScope: String
        switch permission {
        case "settings:write": requiredScope = "orchestration:operate"
        case "filesystem:read": requiredScope = "orchestration:read"
        default: requiredScope = permission
        }
        return .init(message: message, requiredScope: requiredScope, requiredPermission: permission)
    }

    private func grants(_ scope: String) -> Bool {
        guard authenticated else { return false }
        if let permissions { return permissions.contains(scope) }
        if scopes?.contains(scope) == true { return true }
        guard serverUpdateScope == nil else { return false }
        let parent: String?
        switch scope {
        case "settings:write": parent = "orchestration:operate"
        case "filesystem:read": parent = "orchestration:read"
        default: parent = nil
        }
        return parent.map { scopes?.contains($0) == true } ?? false
    }
}
