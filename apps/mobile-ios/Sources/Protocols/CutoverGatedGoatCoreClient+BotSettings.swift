import Foundation

// Settings > GOAT Bot, Channels and Connectors through the cutover gate (Settings lane).
extension CutoverGatedGoatCoreClient {
    public func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] {
        try await ensureCutoverAllowed(operation: "loading bot alert settings")
        return try await underlying.loadBotAlertSettings()
    }
    public func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws {
        try await ensureCutoverAllowed(operation: "updating bot alert settings")
        try await underlying.setBotAlertSettings(environmentID: environmentID, choice: choice)
    }
    public func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot home settings")
        return try await underlying.loadBotSettingsHome()
    }
    public func changeBotSettingsHome(environmentID: String) async throws {
        try await ensureCutoverAllowed(operation: "changing bot home")
        try await underlying.changeBotSettingsHome(environmentID: environmentID)
    }
    public func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot channels")
        return try await underlying.loadBotSettingsChannels()
    }
    public func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot connectors")
        return try await underlying.loadBotSettingsConnectors()
    }
    public func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        try await ensureCutoverAllowed(operation: "updating bot connector")
        try await underlying.setBotSettingsConnectorEnabled(id: id, enabled: enabled)
    }

    public func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult {
        try await ensureCutoverAllowed(operation: "managing bot channels")
        return try await underlying.performBotChannelOperation(operation)
    }
    public func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? {
        try await ensureCutoverAllowed(operation: "managing connectors")
        return try await underlying.performSettingsConnectorAction(action)
    }
    public func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot profile")
        return try await underlying.loadBotProfileSettings(environmentID: environmentID)
    }
    public func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        try await ensureCutoverAllowed(operation: "renaming bot profile")
        try await underlying.renameBotProfile(environmentID: environmentID, botID: botID, name: name)
    }
    public func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        try await ensureCutoverAllowed(operation: "changing bot archive status")
        try await underlying.setBotProfileArchived(environmentID: environmentID, botID: botID, archived: archived)
    }
    public func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        try await ensureCutoverAllowed(operation: "resetting bot memory")
        try await underlying.resetSettingsBotMemory(environmentID: environmentID, botID: botID)
    }
    public func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        try await ensureCutoverAllowed(operation: "resetting bot session")
        try await underlying.resetSettingsBotSession(environmentID: environmentID, threadID: threadID)
    }
    public func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws {
        try await ensureCutoverAllowed(operation: "changing bot memory isolation")
        try await underlying.setSettingsBotMemoryIsolation(environmentID: environmentID, botID: botID, excluded: excluded)
    }
    public func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "uploading bot avatar")
        return try await underlying.uploadSettingsBotAvatar(environmentID: environmentID, data: data, mimeType: mimeType)
    }
    public func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws {
        try await ensureCutoverAllowed(operation: "updating bot profile")
        try await underlying.updateSettingsBotProfile(environmentID: environmentID, botID: botID, name: name, avatarImageURL: avatarImageURL)
    }
    public func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate {
        try await ensureCutoverAllowed(operation: "generating bot avatar")
        return try await underlying.generateSettingsBotAvatar(environmentID: environmentID, prompt: prompt, model: model)
    }
    public func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "adopting bot avatar")
        return try await underlying.adoptSettingsBotAvatar(environmentID: environmentID, mediaID: mediaID)
    }
    public func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        try await ensureCutoverAllowed(operation: "loading bot model settings")
        return try await underlying.loadSettingsBotModels(environmentID: environmentID)
    }
    public func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws {
        try await ensureCutoverAllowed(operation: "changing bot model")
        try await underlying.setSettingsBotModel(environmentID: environmentID, botID: botID, selection: selection)
    }
    public func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws {
        try await ensureCutoverAllowed(operation: "changing bot backup models")
        try await underlying.setSettingsBotFallbacks(environmentID: environmentID, botID: botID, fallbacks: fallbacks)
    }
    public func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws {
        try await ensureCutoverAllowed(operation: "saving bot profile")
        try await underlying.saveSettingsBotProfile(environmentID: environmentID, botID: botID, update: update)
    }
    public func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult {
        try await ensureCutoverAllowed(operation: "creating bot")
        return try await underlying.createBotProfile(request)
    }
    public func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot {
        try await ensureCutoverAllowed(operation: "loading proactive bot settings")
        return try await underlying.loadSettingsBotProactive(environmentID: environmentID)
    }
    public func saveSettingsBotProactive(environmentID: String, settings: SettingsBotProactiveSettings) async throws {
        try await ensureCutoverAllowed(operation: "saving proactive bot settings")
        try await underlying.saveSettingsBotProactive(environmentID: environmentID, settings: settings)
    }
    public func runSettingsBotProactive(environmentID: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "running proactive bot")
        return try await underlying.runSettingsBotProactive(environmentID: environmentID)
    }
    public func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws {
        try await ensureCutoverAllowed(operation: "updating proactive Discord token")
        try await underlying.setSettingsBotProactiveDiscordToken(environmentID: environmentID, token: token)
    }
    public func unmuteSettingsBotProactiveSource(environmentID: String, kind: String, sourceID: String) async throws {
        try await ensureCutoverAllowed(operation: "unmuting proactive source")
        try await underlying.unmuteSettingsBotProactiveSource(environmentID: environmentID, kind: kind, sourceID: sourceID)
    }
    public func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        try await ensureCutoverAllowed(operation: "changing bot routing")
        try await underlying.setSettingsBotRouting(environmentID: environmentID, update: update)
    }
    public func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data {
        try await ensureCutoverAllowed(operation: "loading bot avatar")
        return try await underlying.loadSettingsBotAvatar(environmentID: environmentID, path: path)
    }
}
