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
                proactive: { id in SettingsBotProactiveModel(
                    load: { try await client.loadSettingsBotProactive(environmentID: id) },
                    save: { try await client.saveSettingsBotProactive(environmentID: $0, settings: $1) },
                    run: { try await client.runSettingsBotProactive(environmentID: $0) },
                    token: { try await client.setSettingsBotProactiveDiscordToken(environmentID: $0, token: $1) },
                    unmute: { try await client.unmuteSettingsBotProactiveSource(environmentID: $0, kind: $1, sourceID: $2) }
                ) },
                api: botApiModel(client)
            )) { SettingsBotHomePage(model: $0, preferences: context.preferences) }) },
            .settingsChannels: { _, _ in AnyView(SettingsStatefulPage(SettingsBotChannelsModel(
                load: { try await client.loadBotSettingsChannels() }, callbackScheme: context.identity.urlScheme,
                run: { try await client.performBotChannelOperation($0) },
                acceptsScheme: { GoatDeepLink.acceptsScheme($0) }
            )) { SettingsBotChannelsPage(model: $0, callbackScheme: context.identity.urlScheme) }) },
            .settingsConnectors: { _, open in AnyView(SettingsStatefulPage(SettingsBotConnectorsModel(
                load: { try await client.loadBotSettingsConnectors() }, canOpen: context.canOpenExternal,
                onOpen: open, callbackScheme: context.identity.urlScheme, setEnabled: { try await client.setBotSettingsConnectorEnabled(id: $0, enabled: $1) },
                perform: { try await client.performSettingsConnectorAction($0) },
                acceptsScheme: { GoatDeepLink.acceptsScheme($0) },
                computerService: client as? any SettingsConnectorComputersServing
            )) { SettingsBotConnectorsPage(model: $0) }) },
        ]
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
