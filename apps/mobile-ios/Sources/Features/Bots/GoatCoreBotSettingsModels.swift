import Foundation

// RN: SettingsGoatBotRouteScreen.tsx:76-179; useMobileGoatBotHomeSettings.ts:25-137.
public struct SettingsBotHomeTarget: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let connected: Bool
    public let supportsHome: Bool
    public let supportsBot: Bool
    public let writable: Bool
    public init(id: String, label: String, connected: Bool, supportsHome: Bool, supportsBot: Bool, writable: Bool) {
        self.id = id; self.label = label; self.connected = connected
        self.supportsHome = supportsHome; self.supportsBot = supportsBot; self.writable = writable
    }
}

public struct SettingsBotHomeSnapshot: Equatable, Sendable {
    public let supported: Bool
    public let homeID: String?
    public let targets: [SettingsBotHomeTarget]
    public let resolutionKnown: Bool
    public let proactiveEnvironmentID: String?
    // RN SettingsGoatBotRouteScreen.tsx:43-74: a supported cluster never falls back from an unknown home.
    public var resolvedProactiveTargetID: String? {
        guard supported else { return proactiveEnvironmentID }
        guard resolutionKnown, let homeID, targets.contains(where: { $0.id == homeID }) else { return nil }
        return homeID
    }
    public init(supported: Bool, homeID: String?, targets: [SettingsBotHomeTarget], resolutionKnown: Bool,
                proactiveEnvironmentID: String? = nil) {
        self.supported = supported; self.homeID = homeID; self.targets = targets; self.resolutionKnown = resolutionKnown
        self.proactiveEnvironmentID = proactiveEnvironmentID
    }
}

// RN: mobileBotChannels.ts:16-36 and useMobileBotChannels.ts:121-179.
public enum SettingsBotChannelPlatform: String, CaseIterable, Sendable {
    case slack, discord, telegram
    public var label: String { rawValue.capitalized }
}

public struct SettingsBotChannelLinkedUser: Identifiable, Equatable, Sendable {
    public let id: String
    public let displayName: String?
    public let goatAccountID: String
    public init(id: String, displayName: String?, goatAccountID: String) {
        self.id = id; self.displayName = displayName; self.goatAccountID = goatAccountID
    }
}

public struct SettingsBotChannelBinding: Equatable, Sendable {
    public let scopeID: String
    public let botID: String
    /// The channel's name as the computer saved it. Every save sends it back, or the computer forgets it.
    public let label: String?
    public init(scopeID: String, botID: String, label: String? = nil) {
        self.scopeID = scopeID; self.botID = botID; self.label = label
    }
}

/// Where a connection listens: everywhere, or only in the listed channels (ChannelScope, bot_channels.rs).
public struct SettingsBotChannelScope: Equatable, Sendable {
    public var isListed: Bool
    public var channelIDs: [String]
    public init(isListed: Bool, channelIDs: [String]) { self.isListed = isListed; self.channelIDs = channelIDs }
}

public struct SettingsSlackScopeReport: Equatable, Sendable {
    public let granted: [String]?
    public let missingRequired: [String]
    public let missingFeature: [String]
    public init(granted: [String]?, missingRequired: [String], missingFeature: [String]) {
        self.granted = granted; self.missingRequired = missingRequired; self.missingFeature = missingFeature
    }
}

public struct SettingsBotChannelConnection: Identifiable, Equatable, Sendable {
    public let id: String
    public let platform: SettingsBotChannelPlatform
    public let name: String
    public let status: String
    public var linkedUsers: [SettingsBotChannelLinkedUser]
    public var mode: String?
    public let externalScopeID: String?
    public let authMode: String?
    public let runtimeMode: String?
    public let inboundDirect: Bool?
    public let outboundDirect: Bool?
    public let attachmentNote: String?
    public let lastError: String?
    public let remoteRevokeWarning: String?
    public var bindings: [SettingsBotChannelBinding]
    public let scopeReport: SettingsSlackScopeReport?
    /// Nil when the computer does not report it.
    public var channelScope: SettingsBotChannelScope?
    public var toolOptIns: SettingsSlackToolOptIns?
    public var hasUserToken: Bool?
    public init(id: String, platform: SettingsBotChannelPlatform, name: String, status: String, linkedUsers: [SettingsBotChannelLinkedUser] = [], mode: String? = nil, externalScopeID: String? = nil, authMode: String? = nil, runtimeMode: String? = nil, inboundDirect: Bool? = nil, outboundDirect: Bool? = nil, attachmentNote: String? = nil, lastError: String? = nil, remoteRevokeWarning: String? = nil, bindings: [SettingsBotChannelBinding] = [], scopeReport: SettingsSlackScopeReport? = nil) {
        self.id = id; self.platform = platform; self.name = name; self.status = status; self.linkedUsers = linkedUsers
        self.mode = mode; self.externalScopeID = externalScopeID; self.authMode = authMode; self.runtimeMode = runtimeMode
        self.inboundDirect = inboundDirect; self.outboundDirect = outboundDirect; self.attachmentNote = attachmentNote
        self.lastError = lastError; self.remoteRevokeWarning = remoteRevokeWarning
        self.bindings = bindings; self.scopeReport = scopeReport
    }
}

public struct SettingsSlackToolOptIns: Hashable, Sendable {
    public var members: Bool
    public var history: Bool
    public var search: Bool
    public var historyChannelIDs: [String]
    public init(members: Bool, history: Bool, search: Bool, historyChannelIDs: [String]) {
        self.members = members; self.history = history; self.search = search; self.historyChannelIDs = historyChannelIDs
    }
}

public struct SettingsLegacySlackConfiguration: Equatable, Sendable {
    public let connectionID: String
    public let hasAppToken: Bool
    public let hasBotToken: Bool
    public let status: String
    public let lastError: String?
    public let teamID: String?
    public let botUserID: String?
    public let authMode: String
    public let runtimeMode: String
    public var linkedUsers: [SettingsBotChannelLinkedUser]
    public var toolOptIns: SettingsSlackToolOptIns
    public let hasUserToken: Bool?
    public let scopeReport: SettingsSlackScopeReport?
    public init(connectionID: String, hasAppToken: Bool, hasBotToken: Bool, status: String, teamID: String?, botUserID: String?, authMode: String, runtimeMode: String, linkedUsers: [SettingsBotChannelLinkedUser], toolOptIns: SettingsSlackToolOptIns, hasUserToken: Bool? = nil, scopeReport: SettingsSlackScopeReport? = nil, lastError: String? = nil) {
        self.connectionID = connectionID; self.hasAppToken = hasAppToken; self.hasBotToken = hasBotToken
        self.status = status; self.teamID = teamID; self.botUserID = botUserID; self.authMode = authMode; self.runtimeMode = runtimeMode
        self.linkedUsers = linkedUsers; self.toolOptIns = toolOptIns; self.hasUserToken = hasUserToken; self.scopeReport = scopeReport; self.lastError = lastError
    }
}

public enum SettingsBotLegacySlackState: Equatable, Sendable {
    case checking(computer: String)
    case unsupported(computer: String)
    case desktopOnly(computer: String)
    case ready(computer: String, config: SettingsLegacySlackConfiguration?)
    case error(computer: String, message: String)
}

public enum SettingsBotChannelsSnapshot: Equatable, Sendable {
    case noComputer
    case offline(computer: String)
    case legacySlack(SettingsBotLegacySlackState)
    case available(computer: String, connections: [SettingsBotChannelConnection])
}

public struct SettingsConnectorAccount: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let authKind: String
    public let isDefault: Bool
    public let needsSignIn: Bool
    public init(id: String, label: String, authKind: String, isDefault: Bool = false, needsSignIn: Bool = false) {
        self.id = id; self.label = label; self.authKind = authKind; self.isDefault = isDefault; self.needsSignIn = needsSignIn
    }
}

public struct SettingsConnectorToolSummary: Identifiable, Equatable, Sendable {
    public let toolName: String
    public let actionClass: String
    public var id: String { toolName }
    public init(toolName: String, actionClass: String) { self.toolName = toolName; self.actionClass = actionClass }
}

public struct SettingsConnectorToolTier: Identifiable, Equatable, Sendable {
    public let toolName: String
    public let tier: String
    public let updatedAtMs: Int64
    public var id: String { toolName }
    public init(toolName: String, tier: String, updatedAtMs: Int64) {
        self.toolName = toolName; self.tier = tier; self.updatedAtMs = updatedAtMs
    }
}

public struct SettingsConnectorBotReadOnlyAllow: Identifiable, Equatable, Sendable {
    public let botID: String
    public let connectorID: String
    public let accountID: String
    public let toolName: String
    public var id: String { "\(botID):\(connectorID):\(accountID):\(toolName)" }
    public init(botID: String, connectorID: String, accountID: String, toolName: String) {
        self.botID = botID; self.connectorID = connectorID; self.accountID = accountID; self.toolName = toolName
    }
}

public enum SettingsConnectorAccountMutation: Equatable, Sendable {
    case addOrRename(accountID: String, label: String)
    case setDefault(accountID: String)
    case remove(accountID: String)
}

public enum SettingsConnectorDetailAction: Equatable, Sendable {
    case setToolTier(connectorID: String, toolName: String, tier: String?)
    case setDefaultWriteTier(String?)
    case revokeBotReadOnlyAllow(SettingsConnectorBotReadOnlyAllow)
    case updateConnector(connectorID: String, customInstructions: String?, accountAction: SettingsConnectorAccountMutation?)
    case completeOAuthCallback(callbackURL: String)
}

// RN: useMobileConnectors.ts:43-60, 147-154 and 190-201.
public struct SettingsBotConnector: Identifiable, Equatable, Sendable {
    public let id: String
    public let displayName: String
    public let enabled: Bool
    public let onboardingState: String
    public let health: String
    public let healthDetail: String?
    public let oauthSupported: Bool
    public let surfaceHash: String?
    public let catalogPresetID: String?
    public let customInstructions: String?
    public let accounts: [SettingsConnectorAccount]
    public let connectorTools: [SettingsConnectorToolSummary]
    public let toolTiers: [SettingsConnectorToolTier]
    public let botReadOnlyAllows: [SettingsConnectorBotReadOnlyAllow]
    public let defaultWriteTier: String?
    public init(id: String, displayName: String, enabled: Bool, onboardingState: String, health: String, healthDetail: String? = nil, oauthSupported: Bool = false, surfaceHash: String? = nil, catalogPresetID: String? = nil, customInstructions: String? = nil, accounts: [SettingsConnectorAccount] = [], connectorTools: [SettingsConnectorToolSummary] = [], toolTiers: [SettingsConnectorToolTier] = [], botReadOnlyAllows: [SettingsConnectorBotReadOnlyAllow] = [], defaultWriteTier: String? = nil) {
        self.id = id; self.displayName = displayName; self.enabled = enabled
        self.onboardingState = onboardingState; self.health = health; self.healthDetail = healthDetail
        self.oauthSupported = oauthSupported; self.surfaceHash = surfaceHash; self.catalogPresetID = catalogPresetID
        self.customInstructions = customInstructions; self.accounts = accounts; self.connectorTools = connectorTools
        self.toolTiers = toolTiers; self.botReadOnlyAllows = botReadOnlyAllows; self.defaultWriteTier = defaultWriteTier
    }
}
public enum SettingsBotConnectorsSnapshot: Equatable, Sendable {
    case noComputer
    case available(connectors: [SettingsBotConnector])
    case detailed(connectors: [SettingsBotConnector], bots: [SettingsConnectorBot], grants: [SettingsConnectorGrant], approvals: [SettingsConnectorApproval], builtIns: [SettingsConnectorBuiltIn])
}
