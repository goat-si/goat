import SwiftUI

extension SettingsPageDestinations {
    @MainActor
    public static func botSettingsBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        let client = context.client
        return [
            .settingsGoatBot: { _, _ in AnyView(SettingsStatefulPage(SettingsBotHomeModel(
                load: { try await client.loadBotSettingsHome() },
                changeHome: { try await client.changeBotSettingsHome(environmentID: $0) },
                alerts: SettingsBotAlertsModel(
                    load: { try await client.loadBotAlertSettings() },
                    save: { try await client.setBotAlertSettings(environmentID: $0, choice: $1) }
                ),
                profile: { id in SettingsBotProfileModel(
                    load: { try await client.loadBotProfileSettings(environmentID: id) },
                    rename: { try await client.renameBotProfile(environmentID: $0, botID: $1, name: $2) },
                    setArchived: { try await client.setBotProfileArchived(environmentID: $0, botID: $1, archived: $2) },
                    resetMemory: { try await client.resetSettingsBotMemory(environmentID: $0, botID: $1) },
                    resetSession: { try await client.resetSettingsBotSession(environmentID: $0, threadID: $1) },
                    setMemoryIsolation: { try await client.setSettingsBotMemoryIsolation(environmentID: $0, botID: $1, excluded: $2) },
                    uploadAvatar: { try await client.uploadSettingsBotAvatar(environmentID: $0, data: $1, mimeType: $2) },
                    updateProfile: { try await client.updateSettingsBotProfile(environmentID: $0, botID: $1, name: $2, avatarImageURL: $3) },
                    generateAvatar: { try await client.generateSettingsBotAvatar(environmentID: $0, prompt: $1, model: $2) },
                    adoptAvatar: { try await client.adoptSettingsBotAvatar(environmentID: $0, mediaID: $1) },
                    saveProfile: { try await client.saveSettingsBotProfile(environmentID: $0, botID: $1, update: $2) },
                    loadAvatar: { try await client.loadSettingsBotAvatar(environmentID: $0, path: $1) }
                ) },
                models: { id in SettingsBotModelsModel(
                    load: { try await client.loadSettingsBotModels(environmentID: id) },
                    saveFallbacks: { try await client.setSettingsBotFallbacks(environmentID: $0, botID: $1, fallbacks: $2) },
                    selectModel: { try await client.setSettingsBotModel(environmentID: $0, botID: $1, selection: $2) },
                    saveRouting: { try await client.setSettingsBotRouting(environmentID: $0, update: $1) }
                ) },
                proactive: { proactiveModel(client, environmentID: $0) },
                api: botApiModel(client),
                tools: botToolsModel(client)
            )) { SettingsBotHomePage(model: $0, preferences: context.preferences) }) },
            .settingsChannels: { _, _ in AnyView(SettingsStatefulPage(channelsModel(context)) { SettingsBotChannelsPage(model: $0, callbackScheme: context.identity.urlScheme) }) },
            .settingsConnectors: { _, open in AnyView(SettingsStatefulPage(connectorsModel(context, open: open)) { SettingsBotConnectorsPage(model: $0) }) },
            .settingsAgentApprovals: { _, _ in AnyView(SettingsStatefulPage(agentApprovalsModel(context)) { SettingsAgentApprovalsPage(model: $0) }) },
        ]
    }

    @MainActor
    private static func agentApprovalsModel(_ context: SettingsPageContext) -> AgentApprovalsModel {
        let client = context.client
        let computerService = client as? any SettingsConnectorComputersServing
        let detailService = client as? any SettingsConnectorDetailsServing
        final class PinnedComputerBox { var environmentID: String? }
        let pinned = PinnedComputerBox()
        return AgentApprovalsModel(
            loadSnapshot: {
                if let computerService, let computers = try await computerService.connectorComputers() {
                    guard let chosen = computers.first(where: \.connected)?.id ?? computers.first?.id else {
                        return .noComputer
                    }
                    let snapshot = try await computerService.loadConnectors(environmentID: chosen)
                    if snapshot != .noComputer {
                        pinned.environmentID = chosen
                    }
                    return snapshot
                }
                let snapshot = try await client.loadBotSettingsConnectors()
                if snapshot != .noComputer {
                    pinned.environmentID = nil
                }
                return snapshot
            },
            revokeStandingGrant: { grantID in
                if let computerService, let envID = pinned.environmentID {
                    _ = try await computerService.performConnectorAction(environmentID: envID, .revokeGrant(id: grantID))
                } else {
                    _ = try await client.performSettingsConnectorAction(.revokeGrant(id: grantID))
                }
            },
            revokeBotAllow: { allow in
                guard let detailService else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "performSettingsConnectorDetailAction")
                }
                if let envID = pinned.environmentID {
                    try await detailService.performConnectorDetailAction(environmentID: envID, .revokeBotReadOnlyAllow(allow))
                } else {
                    try await detailService.performSettingsConnectorDetailAction(.revokeBotReadOnlyAllow(allow))
                }
            },
            waitingCount: context.waitingCount,
            openInbox: context.openInbox
        )
    }
}

extension SettingsPageDestinations {
    @MainActor
    private static func proactiveModel(_ client: any GoatCoreClientProtocol, environmentID: String) -> SettingsBotProactiveModel {
        var savePatch: SettingsBotProactiveModel.SavePatch?
        var live: SettingsBotProactiveModel.Live?
        if let patcher = client as? any SettingsBotProactivePatchSaving {
            savePatch = { id, change in try await patcher.saveSettingsBotProactive(environmentID: id, change: change) }
            live = { id in await patcher.liveSettingsBotProactive(environmentID: id) }
        }
        return SettingsBotProactiveModel(
            load: { try await client.loadSettingsBotProactive(environmentID: environmentID) },
            save: { try await client.saveSettingsBotProactive(environmentID: $0, settings: $1) },
            savePatch: savePatch,
            live: live,
            run: { try await client.runSettingsBotProactive(environmentID: $0) },
            token: { try await client.setSettingsBotProactiveDiscordToken(environmentID: $0, token: $1) },
            unmute: { try await client.unmuteSettingsBotProactiveSource(environmentID: $0, kind: $1, sourceID: $2) },
            workMachine: { id, machineID in
                guard let saver = client as? any SettingsBotProactiveWorkMachineSaving else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "setProactiveWorkMachine")
                }
                try await saver.setSettingsBotProactiveWorkMachine(environmentID: id, machineID: machineID)
            }
        )
    }

    /// Nil for a client without the tool requests (previews): the page then shows no tools section.
    @MainActor
    private static func botToolsModel(_ client: any GoatCoreClientProtocol) -> (@MainActor (String) -> SettingsBotToolsModel)? {
        guard let service = client as? any SettingsBotToolsServing else { return nil }
        return { SettingsBotToolsModel(environmentID: $0, service: service) }
    }

    @MainActor
    private static func channelsModel(_ context: SettingsPageContext) -> SettingsBotChannelsModel {
        let client = context.client
        return SettingsBotChannelsModel(
            load: { try await client.loadBotSettingsChannels() }, callbackScheme: context.identity.urlScheme,
            run: { try await client.performBotChannelOperation($0) },
            acceptsScheme: { GoatDeepLink.acceptsScheme($0) },
            listScopes: { platform, connectionID in
                guard let service = client as? any SettingsBotChannelRoutingServing else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "listBotChannelScopes")
                }
                return try await service.listBotChannelScopes(platform: platform, connectionID: connectionID)
            },
            listBots: {
                guard let service = client as? any SettingsBotChannelRoutingServing else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "listBotChannelBots")
                }
                return try await service.listBotChannelBots()
            }
        )
    }

    @MainActor
    private static func connectorsModel(_ context: SettingsPageContext, open: @escaping @MainActor (SettingsRouteRequest) -> Void) -> SettingsBotConnectorsModel {
        connectorsModel(client: context.client, callbackScheme: context.identity.urlScheme, canOpen: context.canOpenExternal, open: open)
    }

    /// Settings > Connectors and Connect Apps on the Bots tab use the same model, so both reach the same computer calls.
    @MainActor
    static func connectorsModel(
        client: any GoatCoreClientProtocol, callbackScheme: String, canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
        open: @escaping @MainActor (SettingsRouteRequest) -> Void, preferredComputerID: String? = nil
    ) -> SettingsBotConnectorsModel {
        SettingsBotConnectorsModel(
            load: { try await client.loadBotSettingsConnectors() }, canOpen: canOpen,
            onOpen: open, callbackScheme: callbackScheme, setEnabled: { try await client.setBotSettingsConnectorEnabled(id: $0, enabled: $1) },
            perform: { try await client.performSettingsConnectorAction($0) },
            acceptsScheme: { GoatDeepLink.acceptsScheme($0) },
            computerService: client as? any SettingsConnectorComputersServing,
            performDetail: { action in
                guard let service = client as? any SettingsConnectorDetailsServing else {
                    throw GoatCoreError.coreBindingNotAttached(operation: "performSettingsConnectorDetailAction")
                }
                try await service.performSettingsConnectorDetailAction(action)
            },
            detailService: client as? any SettingsConnectorDetailsServing,
            preferredComputerID: preferredComputerID
        )
    }
}

extension SettingsPageDestinations {
    /// Nil for a client without the bot API reads (previews): the page then shows no API section.
    @MainActor
    static func botApiModel(_ client: any GoatCoreClientProtocol) -> (@MainActor (String) -> SettingsBotApiModel)? {
        guard let api = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else { return nil }
        return { environmentID in
            SettingsBotApiModel(
                bots: {
                    let listed = try await client.loadBotProfileSettings(environmentID: environmentID).bots.filter { !$0.archived }
                    return (listed.filter(\.isMain) + listed.filter { !$0.isMain }).map { SettingsBotApiBot(id: $0.id, name: $0.name) }
                },
                status: { try await api.queryBotApiStatus(environmentID: environmentID, botID: $0) },
                attempts: { try await api.listBotApiAttempts(environmentID: environmentID, botID: $0) }
            )
        }
    }
}

@MainActor
enum SettingsBotPreviewFixtures {
    static func snapshotPages() async -> [(String, AnyView)] {
        let client = PreviewGoatCoreClient()
        let home = SettingsBotHomeModel(load: { try await client.loadBotSettingsHome() }, changeHome: { _ in },
            alerts: SettingsBotAlertsModel(load: { try await client.loadBotAlertSettings() },
                save: { try await client.setBotAlertSettings(environmentID: $0, choice: $1) }),
            profile: { id in SettingsBotProfileModel(
                load: { try await client.loadBotProfileSettings(environmentID: id) },
                rename: { try await client.renameBotProfile(environmentID: $0, botID: $1, name: $2) },
                setArchived: { try await client.setBotProfileArchived(environmentID: $0, botID: $1, archived: $2) },
                resetMemory: { try await client.resetSettingsBotMemory(environmentID: $0, botID: $1) },
                resetSession: { try await client.resetSettingsBotSession(environmentID: $0, threadID: $1) },
                setMemoryIsolation: { try await client.setSettingsBotMemoryIsolation(environmentID: $0, botID: $1, excluded: $2) },
                uploadAvatar: { try await client.uploadSettingsBotAvatar(environmentID: $0, data: $1, mimeType: $2) },
                updateProfile: { try await client.updateSettingsBotProfile(environmentID: $0, botID: $1, name: $2, avatarImageURL: $3) },
                generateAvatar: { try await client.generateSettingsBotAvatar(environmentID: $0, prompt: $1, model: $2) },
                adoptAvatar: { try await client.adoptSettingsBotAvatar(environmentID: $0, mediaID: $1) },
                saveProfile: { try await client.saveSettingsBotProfile(environmentID: $0, botID: $1, update: $2) },
                loadAvatar: { try await client.loadSettingsBotAvatar(environmentID: $0, path: $1) }
            ) },
            models: { id in SettingsBotModelsModel(
                load: { try await client.loadSettingsBotModels(environmentID: id) },
                saveFallbacks: { try await client.setSettingsBotFallbacks(environmentID: $0, botID: $1, fallbacks: $2) },
                selectModel: { try await client.setSettingsBotModel(environmentID: $0, botID: $1, selection: $2) },
                saveRouting: { try await client.setSettingsBotRouting(environmentID: $0, update: $1) }
            ) },
            proactive: { id in SettingsBotProactiveModel(
                load: { try await client.loadSettingsBotProactive(environmentID: id) },
                save: { try await client.saveSettingsBotProactive(environmentID: $0, settings: $1) },
                run: { try await client.runSettingsBotProactive(environmentID: $0) },
                token: { try await client.setSettingsBotProactiveDiscordToken(environmentID: $0, token: $1) },
                unmute: { try await client.unmuteSettingsBotProactiveSource(environmentID: $0, kind: $1, sourceID: $2) }
            ) })
        let channels = SettingsBotChannelsModel(load: { try await client.loadBotSettingsChannels() })
        let connectors = SettingsBotConnectorsModel(load: { try await client.loadBotSettingsConnectors() }, canOpen: { _ in false }, onOpen: { _ in })
        await home.refresh(); await channels.refresh(); await connectors.refresh()
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        return [
            ("settings-bot-home", AnyView(NavigationStack { SettingsBotHomePage(model: home, preferences: preferences) })),
            ("settings-bot-channels", AnyView(NavigationStack { SettingsBotChannelsPage(model: channels) })),
            ("settings-bot-connectors", AnyView(NavigationStack { SettingsBotConnectorsPage(model: connectors) })),
        ]
    }
}
