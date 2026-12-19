import Foundation

/// Legacy RPC scope and transport filtering; callers must also check the advertised Memory capability.
/// packages/contracts/src/auth.ts:130-169, clientRpcPermissions.ts:84-113,344-352,
/// hubProxy.ts:166-173; packages/client-runtime/src/goat2/phonePolicy.ts:130-139.
public struct SettingsMemoryPermissions: Equatable, Sendable {
    private let snapshot: GoatCoreLegacyMemoryAccessSnapshot

    public init(snapshot: GoatCoreLegacyMemoryAccessSnapshot) { self.snapshot = snapshot }
    public init(authenticated: Bool, scopes: [String]? = nil, permissions: [String]? = nil,
                serverUpdateScope: String? = nil, proxiedByHub: Bool, isGoat2Pen: Bool) {
        snapshot = .init(authenticated: authenticated, scopes: scopes, permissions: permissions,
            serverUpdateScope: serverUpdateScope, proxiedByHub: proxiedByHub, isGoat2Pen: isGoat2Pen)
    }

    private func grants(_ scope: String) -> Bool {
        guard snapshot.authenticated else { return false }
        if let permissions = snapshot.permissions { return permissions.contains(scope) }
        if snapshot.scopes?.contains(scope) == true { return true }
        guard snapshot.serverUpdateScope == nil else { return false }
        let parent: String?
        switch scope {
        case "settings:write": parent = "orchestration:operate"
        case "filesystem:read": parent = "orchestration:read"
        default: parent = nil
        }
        return parent.map { snapshot.scopes?.contains($0) == true } ?? false
    }

    public var canRead: Bool { !snapshot.proxiedByHub && grants("memory:read") }
    public var canWrite: Bool { !snapshot.proxiedByHub && grants("memory:write") }
    public var canReadSource: Bool { canRead && grants("orchestration:read") }
    /// Covers legacy hub settings, owner policy, reconciliation and report retry. GOAT 2 phone frames
    /// expose these legacy RPCs only to the local UI or desktop (phonePolicy.ts:84-90,130-139).
    public var canAdminister: Bool { !snapshot.proxiedByHub && !snapshot.isGoat2Pen && grants("settings:write") }
    public var canImport: Bool { canWrite && !snapshot.isGoat2Pen && grants("filesystem:read") }
    public var canCompareImports: Bool { canImport && grants("memory:read") }
    public var canRevert: Bool { canWrite && !snapshot.isGoat2Pen }
    public var canMutateSuggestions: Bool { canWrite && !snapshot.isGoat2Pen }
}
