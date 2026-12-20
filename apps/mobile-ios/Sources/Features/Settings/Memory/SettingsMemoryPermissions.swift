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

    public var canRead: Bool { snapshot.allows(.read) }
    public var canWrite: Bool { snapshot.allows(.write) }
    public var canReadSource: Bool { snapshot.allows(.readSource) }
    /// Covers legacy hub settings, owner policy, reconciliation and report retry. GOAT 2 phone frames
    /// expose these legacy RPCs only to the local UI or desktop (phonePolicy.ts:84-90,130-139).
    public var canAdminister: Bool { snapshot.allows(.administer) }
    public var canImport: Bool { snapshot.allows(.importProvider) }
    public var canCompareImports: Bool { snapshot.allows(.compareImports) }
    public var canRevert: Bool { snapshot.allows(.revert) }
    public var canMutateSuggestions: Bool { snapshot.allows(.mutateSuggestions) }
}
