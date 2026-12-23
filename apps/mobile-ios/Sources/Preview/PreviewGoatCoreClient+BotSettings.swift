import Foundation

extension PreviewGoatCoreClient {
    /// One pending owner approval in the demo launch only (keeper device walks: Deny and Approve on Settings >
    /// Connectors). Tests and previews run without the launch argument and start with none.
    static func demoConnectorApprovals(arguments: [String] = ProcessInfo.processInfo.arguments) -> [SettingsConnectorApproval] {
        #if DEBUG
        guard arguments.contains("-goat-preview-demo") else { return [] } // GoatPreviewDemoLaunch.argument
        return [SettingsConnectorApproval(
            id: "demo-approval", hash: "demo", connectorID: "mail",
            origin: .init(threadID: "thr-ios-scaffold", botName: "GOAT Bot", role: "main", depth: 0),
            details: .draft(from: "you@example.invalid", to: ["team@example.invalid"], cc: [], bcc: [],
                            subject: "Weekly update", body: "Here is this week's summary.", attachmentNames: [])
        )]
        #else
        return []
        #endif
    }
    public func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] {
        try checkForcedError()
        return lock.withLock { botAlertComputers }
    }
    public func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = botAlertComputers.firstIndex(where: { $0.id == environmentID }),
                  botAlertComputers[index].connected, botAlertComputers[index].supportsAttention,
                  botAlertComputers[index].writable else {
                throw GoatCoreError.environmentOffline(environmentID: environmentID)
            }
            botAlertComputers[index].alerts = choice
        }
    }
    public func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot {
        try checkForcedError()
        return .init(supported: true, homeID: "studio", targets: [
            .init(id: "studio", label: "Studio", connected: true, supportsHome: true, supportsBot: true, writable: true),
        ], resolutionKnown: true, proactiveEnvironmentID: "studio")
    }
    public func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot {
        try checkForcedError()
        return lock.withLock { previewChannelSnapshot }
    }
    public func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot {
        try checkForcedError()
        return lock.withLock { .detailed(connectors: previewConnectors, bots: previewConnectorBots, grants: previewConnectorGrants, approvals: previewConnectorApprovals, builtIns: previewConnectorBuiltIns, catalog: previewConnectorCatalog) }
    }
    public func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let index = previewConnectors.firstIndex(where: { $0.id == id }) else {
                throw GoatCoreError.rpcFailure(message: "Connector not found")
            }
            let current = previewConnectors[index]
            guard !enabled || current.onboardingState != "pending_approval" else {
                throw GoatCoreError.rpcFailure(message: "Preview connector requires approval")
            }
            previewConnectors[index] = .init(id: current.id, displayName: current.displayName, enabled: enabled,
                                              onboardingState: current.onboardingState, health: current.health,
                                              healthDetail: current.healthDetail, oauthSupported: current.oauthSupported, surfaceHash: current.surfaceHash, catalogPresetID: current.catalogPresetID)
        }
    }
    public func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult {
        try checkForcedError()
        return try lock.withLock {
            if case let .legacySlack(.ready(computer, config?)) = previewChannelSnapshot {
                var updated = config
                switch operation {
                case let .legacyTestPing(id), let .legacyReconnect(id), let .legacyIssueLinkCode(id):
                    guard id == config.connectionID else { throw GoatCoreError.rpcFailure(message: "Preview connection not found") }
                    if case .legacyIssueLinkCode = operation { return .linkCode(code: "PREVIEW", expiresAt: "Preview", deepLinkURL: nil) }
                    return .message("Preview action completed.")
                case let .legacyUnlinkUser(id, userID):
                    guard id == config.connectionID, updated.linkedUsers.contains(where: { $0.id == userID }) else {
                        throw GoatCoreError.rpcFailure(message: "Preview user not found")
                    }
                    updated.linkedUsers.removeAll { $0.id == userID }
                case let .legacySetToolOptIns(id, options):
                    guard id == config.connectionID else { throw GoatCoreError.rpcFailure(message: "Preview connection not found") }
                    updated.toolOptIns = options
                default: throw GoatCoreError.rpcFailure(message: "This action is unavailable in Preview")
                }
                previewChannelSnapshot = .legacySlack(.ready(computer: computer, config: updated))
                return .message("Agent tools saved.")
            }
            guard case let .available(computer, current) = previewChannelSnapshot else {
                throw GoatCoreError.rpcFailure(message: "Preview channels unavailable")
            }
            var connections = current
            switch operation {
            case let .testPing(platform, id), let .reconnect(platform, id), let .issueLinkCode(platform, id):
                guard connections.contains(where: { $0.id == id && $0.platform == platform }) else {
                    throw GoatCoreError.rpcFailure(message: "Preview connection not found")
                }
                if case .issueLinkCode = operation { return .linkCode(code: "PREVIEW", expiresAt: "Preview", deepLinkURL: nil) }
                return .message("Preview action completed.")
            case let .unlinkUser(platform, id, userID):
                guard let index = connections.firstIndex(where: { $0.id == id && $0.platform == platform }),
                      connections[index].linkedUsers.contains(where: { $0.id == userID }) else {
                    throw GoatCoreError.rpcFailure(message: "Preview user not found")
                }
                connections[index].linkedUsers.removeAll { $0.id == userID }
            case let .updateRouting(platform, id, bindings):
                guard let index = connections.firstIndex(where: { $0.id == id && $0.platform == platform }) else {
                    throw GoatCoreError.rpcFailure(message: "Preview connection not found")
                }
                connections[index].bindings = bindings
            case let .configureByob(platform, id, botToken, appToken, _):
                guard !botToken.isEmpty, platform != .slack || !(appToken ?? "").isEmpty else {
                    throw GoatCoreError.rpcFailure(message: "Preview credentials missing")
                }
                if let id {
                    guard let index = connections.firstIndex(where: { $0.id == id && $0.platform == platform && $0.mode == "byob" }) else {
                        throw GoatCoreError.rpcFailure(message: "Preview connection not found")
                    }
                    connections[index].mode = "byob"
                } else {
                    connections.append(.init(id: UUID().uuidString, platform: platform, name: "Preview bot", status: "disabled", mode: "byob"))
                }
            default: throw GoatCoreError.rpcFailure(message: "This action is unavailable in Preview")
            }
            previewChannelSnapshot = .available(computer: computer, connections: connections)
            return .message("Channel settings saved.")
        }
    }
    public func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? {
        try checkForcedError()
        return try lock.withLock {
            switch action {
            case let .setBotAccess(botID, connectorID, access):
                guard let index = previewConnectorBots.firstIndex(where: { $0.id == botID }),
                      previewConnectors.contains(where: { $0.id == connectorID }) else {
                    throw GoatCoreError.rpcFailure(message: "Preview bot or connector not found")
                }
                let bot = previewConnectorBots[index]
                var bindings = bot.connectorAccess
                bindings[connectorID] = access
                previewConnectorBots[index] = .init(id: bot.id, name: bot.name, defaultAccess: bot.defaultAccess, connectorAccess: bindings)
            case let .revokeGrant(id):
                guard previewConnectorGrants.contains(where: { $0.id == id }) else { throw GoatCoreError.rpcFailure(message: "Grant not found") }
                previewConnectorGrants.removeAll { $0.id == id }
            case let .decideApproval(id, hash, _), let .approveAction(id, hash, _):
                guard previewConnectorApprovals.contains(where: { $0.id == id && $0.hash == hash }) else { throw GoatCoreError.rpcFailure(message: "Approval not found") }
                previewConnectorApprovals.removeAll { $0.id == id }
            case let .saveSecret(connectorID, slotName, value):
                guard previewConnectors.contains(where: { $0.id == connectorID }), !slotName.isEmpty, !value.isEmpty else { throw GoatCoreError.rpcFailure(message: "Invalid secret") }
                previewConnectorSecrets[connectorID + ":" + slotName] = value
            case let .reconsent(id, expectedHash):
                guard let index = previewConnectors.firstIndex(where: { $0.id == id }),
                      previewConnectors[index].onboardingState == "needs_reconsent",
                      !expectedHash.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                      previewConnectors[index].surfaceHash == expectedHash.trimmingCharacters(in: .whitespacesAndNewlines) else {
                    throw GoatCoreError.rpcFailure(message: "Preview re-consent conflict")
                }
                let current = previewConnectors[index]
                previewConnectors[index] = .init(id: current.id, displayName: current.displayName, enabled: current.enabled,
                    onboardingState: "connected", health: "healthy", healthDetail: nil, oauthSupported: current.oauthSupported,
                    surfaceHash: current.surfaceHash, catalogPresetID: current.catalogPresetID)
            case let .revokeOAuth(server):
                guard let index = previewConnectors.firstIndex(where: { $0.id == server && $0.oauthSupported }) else {
                    throw GoatCoreError.rpcFailure(message: "Preview connector not found")
                }
                let current = previewConnectors[index]
                previewConnectors[index] = .init(id: current.id, displayName: current.displayName, enabled: current.enabled,
                    onboardingState: "needs_auth", health: "needs_auth", healthDetail: nil, oauthSupported: current.oauthSupported,
                    surfaceHash: current.surfaceHash, catalogPresetID: current.catalogPresetID)
            case .recordGoogleConsent:
                break
            case .startOAuth, .completeOAuth, .install, .attestPaidGeminiKey:
                throw GoatCoreError.rpcFailure(message: "OAuth is unavailable in Preview")
            }
            return nil
        }
    }
}
