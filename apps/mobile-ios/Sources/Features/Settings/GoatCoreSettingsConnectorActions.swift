import Foundation

// RN: useMobileConnectors.ts:382-453. Secret values are write-only and must not be logged.
public enum SettingsConnectorAction: Equatable, Sendable {
    case reconsent(id: String, expectedSurfaceHash: String)
    case setBotAccess(botID: String, connectorID: String, access: SettingsConnectorAccess)
    case decideApproval(id: String, hash: String, approve: Bool)
    /// Approves a held tool call for one of the scopes its card offers.
    case approveAction(id: String, hash: String, scope: SettingsConnectorApprovalDecisionScope = .once)
    case revokeGrant(id: String)
    case saveSecret(connectorID: String, slotName: String, value: String)
    /// Without an account id the computer signs in the account named "default".
    case startOAuth(server: String, mobileScheme: String, accountID: String? = nil)
    case completeOAuth(state: String, code: String)
    case revokeOAuth(server: String)
    /// Adds an app from the computer's catalog. Only for a computer that says phones may (`phoneCanInstallCatalog`).
    case install(presetID: String)
    /// Tells the computer what the person decided about sending this app's data to the AI the fingerprint names.
    case recordGoogleConsent(connectorID: String, fingerprint: String, consented: Bool)
    /// The person says the Gemini key on the computer is a paid one.
    case attestPaidGeminiKey(providerInstanceID: String, fingerprint: String)
}

public enum SettingsConnectorAccess: String, CaseIterable, Sendable {
    case off, readOnly = "read_only", readWrite = "read_write"
}

// RN: useMobileConnectors.ts:58-145, approval preview and built-in integrations.
public struct SettingsConnectorGrant: Identifiable, Equatable, Sendable {
    public let id: String
    public let accountID: String
    public let connectorID: String
    public let action: String
    public let recipientOrTarget: String
    public let createdAtMs: Int64?
    public init(id: String, accountID: String, connectorID: String, action: String, recipientOrTarget: String, createdAtMs: Int64? = nil) {
        self.id = id; self.accountID = accountID; self.connectorID = connectorID
        self.action = action; self.recipientOrTarget = recipientOrTarget
        self.createdAtMs = createdAtMs
    }
}

public struct SettingsConnectorBuiltIn: Identifiable, Equatable, Sendable {
    public let platform: String
    public let displayName: String
    public let connected: Bool
    public var id: String { platform }
    public init(platform: String, displayName: String, connected: Bool) {
        self.platform = platform; self.displayName = displayName; self.connected = connected
    }
}

public struct SettingsConnectorBot: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let defaultAccess: SettingsConnectorAccess
    public let connectorAccess: [String: SettingsConnectorAccess]
    public init(id: String, name: String, defaultAccess: SettingsConnectorAccess, connectorAccess: [String: SettingsConnectorAccess]) {
        self.id = id; self.name = name; self.defaultAccess = defaultAccess; self.connectorAccess = connectorAccess
    }
}

public struct SettingsConnectorApprovalOrigin: Equatable, Sendable {
    public let threadID: String
    public let parentThreadID: String?
    public let botName: String?
    public let role: String?
    public let depth: Int
    public init(threadID: String, parentThreadID: String? = nil, botName: String?, role: String?, depth: Int) {
        self.threadID = threadID; self.parentThreadID = parentThreadID; self.botName = botName; self.role = role; self.depth = depth
    }
    public var displayText: String {
        if let botName, !botName.isEmpty {
            let shownRole = role ?? GoatL10n.sourceText("subagent")
            return GoatL10n.sourceText("Requested by \(botName) (\(shownRole))")
        }
        return GoatL10n.sourceText("Requested from thread \(threadID)")
    }
}

/// A connector tool call the host holds for a person (`ConnectorApprovalPreview::ExternalAction`, connector.rs:517-550).
public struct SettingsConnectorExternalAction: Equatable, Sendable {
    public let toolName: String
    public let accountID: String
    public let target: String?
    /// `read_only`, `write`, `external_send` or `high_risk_one_shot`, as the host classified the call.
    public let actionClass: String
    public let reason: String
    public let argumentsPreview: String
    public let allowedScopes: [SettingsConnectorApprovalDecisionScope]
    public let expiresAt: Date?
    public init(toolName: String, accountID: String, target: String?, actionClass: String, reason: String, argumentsPreview: String, allowedScopes: [SettingsConnectorApprovalDecisionScope], expiresAt: Date?) {
        self.toolName = toolName; self.accountID = accountID; self.target = target; self.actionClass = actionClass
        self.reason = reason; self.argumentsPreview = argumentsPreview; self.allowedScopes = allowedScopes; self.expiresAt = expiresAt
    }
}

public struct SettingsConnectorApproval: Identifiable, Equatable, Sendable {
    public enum Details: Equatable, Sendable {
        case install(displayName: String, serverURL: String?, command: String?, arguments: [String], allowedDomains: [String], scopes: [String], readTools: [String], writeTools: [String], externalSendTools: [String])
        case draft(from: String, to: [String], cc: [String], bcc: [String], subject: String, body: String, attachmentNames: [String])
        case externalAction(SettingsConnectorExternalAction)
    }
    public let id: String
    public let hash: String
    public let connectorID: String
    public let origin: SettingsConnectorApprovalOrigin?
    public let details: Details
    public init(id: String, hash: String, connectorID: String, origin: SettingsConnectorApprovalOrigin?, details: Details) {
        self.id = id; self.hash = hash; self.connectorID = connectorID; self.origin = origin; self.details = details
    }
}
