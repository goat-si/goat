import Foundation

/// Forwards all `GoatCoreBotSettingsCalling` methods through `DeferredLiveGoatCoreClient` so
/// `CutoverGatedGoatCoreClient` -> `DeferredLiveGoatCoreClient` -> `LiveGoatCoreClient`
/// serves Settings > GOAT Bot, Channels, and Connectors post-cutover.
extension DeferredLiveGoatCoreClient {
    func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot {
        try await resolveForPenPairing().loadBotSettingsHome()
    }

    func changeBotSettingsHome(environmentID: String) async throws {
        try await resolveForPenPairing().changeBotSettingsHome(environmentID: environmentID)
    }

    func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot {
        try await resolveForPenPairing().loadBotSettingsChannels()
    }

    func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot {
        try await resolveForPenPairing().loadBotSettingsConnectors()
    }

    func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        try await resolveForPenPairing().setBotSettingsConnectorEnabled(id: id, enabled: enabled)
    }

    func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] {
        try await resolveForPenPairing().loadBotAlertSettings()
    }

    func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws {
        try await resolveForPenPairing().setBotAlertSettings(environmentID: environmentID, choice: choice)
    }

    func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult {
        try await resolveForPenPairing().performBotChannelOperation(operation)
    }

    func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? {
        try await resolveForPenPairing().performSettingsConnectorAction(action)
    }

    func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        try await resolveForPenPairing().loadBotProfileSettings(environmentID: environmentID)
    }

    func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        try await resolveForPenPairing().renameBotProfile(environmentID: environmentID, botID: botID, name: name)
    }

    func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        try await resolveForPenPairing().setBotProfileArchived(environmentID: environmentID, botID: botID, archived: archived)
    }

    func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        try await resolveForPenPairing().resetSettingsBotMemory(environmentID: environmentID, botID: botID)
    }

    func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        try await resolveForPenPairing().resetSettingsBotSession(environmentID: environmentID, threadID: threadID)
    }

    func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws {
        try await resolveForPenPairing().setSettingsBotMemoryIsolation(environmentID: environmentID, botID: botID, excluded: excluded)
    }

    func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String {
        try await resolveForPenPairing().uploadSettingsBotAvatar(environmentID: environmentID, data: data, mimeType: mimeType)
    }

    func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws {
        try await resolveForPenPairing().updateSettingsBotProfile(
            environmentID: environmentID,
            botID: botID,
            name: name,
            avatarImageURL: avatarImageURL
        )
    }

    func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate {
        try await resolveForPenPairing().generateSettingsBotAvatar(environmentID: environmentID, prompt: prompt, model: model)
    }

    func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String {
        try await resolveForPenPairing().adoptSettingsBotAvatar(environmentID: environmentID, mediaID: mediaID)
    }

    func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        try await resolveForPenPairing().loadSettingsBotModels(environmentID: environmentID)
    }

    func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws {
        try await resolveForPenPairing().setSettingsBotModel(environmentID: environmentID, botID: botID, selection: selection)
    }

    func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws {
        try await resolveForPenPairing().setSettingsBotFallbacks(environmentID: environmentID, botID: botID, fallbacks: fallbacks)
    }

    func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws {
        try await resolveForPenPairing().saveSettingsBotProfile(environmentID: environmentID, botID: botID, update: update)
    }

    func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult {
        try await resolveForPenPairing().createBotProfile(request)
    }

    func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot {
        try await resolveForPenPairing().loadSettingsBotProactive(environmentID: environmentID)
    }

    func saveSettingsBotProactive(environmentID: String, settings: SettingsBotProactiveSettings) async throws {
        try await resolveForPenPairing().saveSettingsBotProactive(environmentID: environmentID, settings: settings)
    }

    func runSettingsBotProactive(environmentID: String) async throws -> String {
        try await resolveForPenPairing().runSettingsBotProactive(environmentID: environmentID)
    }

    func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws {
        try await resolveForPenPairing().setSettingsBotProactiveDiscordToken(environmentID: environmentID, token: token)
    }

    func unmuteSettingsBotProactiveSource(environmentID: String, kind: String, sourceID: String) async throws {
        try await resolveForPenPairing().unmuteSettingsBotProactiveSource(
            environmentID: environmentID,
            kind: kind,
            sourceID: sourceID
        )
    }

    func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        try await resolveForPenPairing().setSettingsBotRouting(environmentID: environmentID, update: update)
    }

    func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data {
        try await resolveForPenPairing().loadSettingsBotAvatar(environmentID: environmentID, path: path)
    }
}
