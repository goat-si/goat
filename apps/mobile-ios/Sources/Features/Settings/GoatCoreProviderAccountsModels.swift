import Foundation

/// Provider account fields read by apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:225-279.
public struct SettingsProviderAccount: Identifiable, Equatable, Sendable {
    public let instanceID: String
    public let driver: String
    public var displayName: String?
    /// The computer-derived account label. It is separate from the person's typed `displayName` and is never written back.
    public let accountName: String?
    public let enabled: Bool
    public let installed: Bool
    public var authStatus: String
    public let authType: String?
    public let email: String?
    public let canLogout: Bool?
    public let canAuthenticate: Bool?
    public let documentationURL: String?
    public var modelRoute: String?
    public let routeState: String?
    public let routeHomeLabel: String?
    public let routeReason: String?
    public let routeEndpoint: String?
    public var status: String?
    public let message: String?
    public let freshness: String?
    public let authSourceInstanceID: String?
    /// Aside only: whether the host lets Aside's goat2 MCP server act as the running GOAT thread.
    public let shareActiveThreadMcp: Bool
    public var id: String { instanceID }
    public init(instanceID: String, driver: String, displayName: String?, enabled: Bool, installed: Bool,
                authStatus: String, authType: String?, email: String?, canLogout: Bool?, canAuthenticate: Bool?,
                documentationURL: String?, modelRoute: String?, routeState: String? = nil, routeHomeLabel: String? = nil,
                routeReason: String? = nil, routeEndpoint: String? = nil,
                status: String? = nil, message: String? = nil, freshness: String? = nil, authSourceInstanceID: String? = nil,
                accountName: String? = nil,
                accentColor: String? = nil, hasHostAccent: Bool = false, configuredKeys: [String] = [],
                shareActiveThreadMcp: Bool = false) {
        self.instanceID = instanceID; self.driver = driver; self.displayName = displayName
        self.accountName = accountName
        self.enabled = enabled; self.installed = installed; self.authStatus = authStatus; self.authType = authType
        self.email = email; self.canLogout = canLogout; self.canAuthenticate = canAuthenticate
        self.documentationURL = documentationURL; self.modelRoute = modelRoute
        self.routeState = routeState; self.routeHomeLabel = routeHomeLabel
        self.routeReason = routeReason; self.routeEndpoint = routeEndpoint
        self.status = status; self.message = message; self.freshness = freshness; self.authSourceInstanceID = authSourceInstanceID
        self.accentColor = accentColor; self.hasHostAccent = hasHostAccent; self.configuredKeys = configuredKeys
        self.shareActiveThreadMcp = shareActiveThreadMcp
    }
    /// `#RRGGBB` of the account's dot (`ProviderAccentStore`); nil draws none.
    public var accentColor: String?
    /// The host sent the colour, so a choice on the phone would not show.
    public let hasHostAccent: Bool
    /// Names of the settings kept on the computer for this account. The host never sends their values.
    public let configuredKeys: [String]
}

/// ProviderAuthState / ProviderAuthInteraction (packages/contracts/src/providerSetup.ts:40-82,129-150).
public struct SettingsProviderAuthMethod: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let canRemove: Bool
    public init(id: String, name: String, canRemove: Bool) {
        self.id = id; self.name = name; self.canRemove = canRemove
    }
}
public struct SettingsProviderCredentialField: Identifiable, Equatable, Sendable {
    public let name: String
    public let label: String
    public let secret: Bool
    public var id: String { name }
    public init(name: String, label: String, secret: Bool) {
        self.name = name; self.label = label; self.secret = secret
    }
}
public enum SettingsProviderAuthInteraction: Equatable, Sendable {
    case browser(id: String, url: String, requiresConsent: Bool, acceptsCallback: Bool)
    case deviceCode(id: String, url: String, userCode: String)
    case terminal(id: String, output: String)
    case credentials(id: String, fields: [SettingsProviderCredentialField])
    public var id: String {
        switch self {
        case let .browser(id, _, _, _), let .deviceCode(id, _, _), let .terminal(id, _), let .credentials(id, _): id
        }
    }
}
public struct SettingsProviderAuthState: Equatable, Sendable {
    public let instanceID: String
    public let phase: String
    public let flowID: String?
    public let authorizationURL: String?
    public let message: String?
    public let methods: [SettingsProviderAuthMethod]?
    public let interaction: SettingsProviderAuthInteraction?
    public init(instanceID: String, phase: String, flowID: String?, authorizationURL: String?, message: String?,
                methods: [SettingsProviderAuthMethod]?, interaction: SettingsProviderAuthInteraction?) {
        self.instanceID = instanceID; self.phase = phase; self.flowID = flowID; self.authorizationURL = authorizationURL
        self.message = message; self.methods = methods; self.interaction = interaction
    }
}
/// Sensitive values are transient and must never be logged (providerSetup.ts:84-106).
public enum SettingsProviderAuthResponse: Sendable {
    case browserAccept
    case terminal(String)
    case credentials([String: String])
}

/// Settings environment data read by SettingsProviderAccountsRouteScreen.tsx:62-113,143-190.
public struct SettingsProviderEnvironment: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let canManageProviders: Bool
    public let canMutateProviderInstance: Bool
    public let canRefreshProviders: Bool
    public let canRemoveAuthMethod: Bool
    public let supportsProviderInstancePreconditions: Bool
    public let isOutdated: Bool?
    public var providerInstances: [String: SettingsProviderJSONValue]
    public var providers: [SettingsProviderAccount]
    public init(id: String, label: String, canManageProviders: Bool, canMutateProviderInstance: Bool,
                canRefreshProviders: Bool, canRemoveAuthMethod: Bool, supportsProviderInstancePreconditions: Bool,
                providerInstances: [String: SettingsProviderJSONValue], providers: [SettingsProviderAccount], isOutdated: Bool? = nil) {
        self.isOutdated = isOutdated
        self.id = id; self.label = label; self.canManageProviders = canManageProviders
        self.canMutateProviderInstance = canMutateProviderInstance; self.canRefreshProviders = canRefreshProviders
        self.canRemoveAuthMethod = canRemoveAuthMethod
        self.supportsProviderInstancePreconditions = supportsProviderInstancePreconditions
        self.providerInstances = providerInstances; self.providers = providers
    }
}

/// Provider instance mutations carry an expected instance for optimistic concurrency (providerInstance.ts).
public enum SettingsProviderInstanceMutation: Sendable {
    case create(instanceID: String, instance: SettingsProviderJSONValue, clientRequestID: String)
    case upsert(instanceID: String, instance: SettingsProviderJSONValue, expectedInstance: SettingsProviderJSONValue?)
    case remove(instanceID: String)
}

/// Host provider-instance refusal codes used by providerInstanceDisplay.ts:197-207.
public struct SettingsProviderRouteError: LocalizedError, Sendable {
    public let code: String
    public let message: String
    public init(code: String, message: String) { self.code = code; self.message = message }
    public var errorDescription: String? { message }
}
