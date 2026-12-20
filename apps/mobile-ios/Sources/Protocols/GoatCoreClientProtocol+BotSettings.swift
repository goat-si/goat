import Foundation

/// Settings > GOAT Bot, Channels and Connectors host calls (Settings lane). GoatCoreClientProtocol inherits it.
public protocol GoatCoreBotSettingsCalling: Sendable {
    func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot
    func changeBotSettingsHome(environmentID: String) async throws
    func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot
    func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot
    func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws
    func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer]
    func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws
    func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult
    func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL?
    func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot
    func renameBotProfile(environmentID: String, botID: String, name: String) async throws
    func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws
    func resetSettingsBotMemory(environmentID: String, botID: String) async throws
    func resetSettingsBotSession(environmentID: String, threadID: String) async throws
    func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws
    func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String
    func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws
    func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate
    func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String
    func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot
    func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws
    func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws
    func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws
    func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult
    func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot
    func saveSettingsBotProactive(environmentID: String, settings: SettingsBotProactiveSettings) async throws
    func runSettingsBotProactive(environmentID: String) async throws -> String
    func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws
    func unmuteSettingsBotProactiveSource(environmentID: String, kind: String, sourceID: String) async throws
    func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws
    func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data
}

public extension GoatCoreBotSettingsCalling {
    func loadBotAlertSettings() async throws -> [SettingsBotAlertComputer] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadBotAlertSettings")
    }
    func setBotAlertSettings(environmentID: String, choice: SettingsBotAlertChoice) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setBotAlertSettings")
    }
    func loadBotSettingsHome() async throws -> SettingsBotHomeSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadBotSettingsHome")
    }
    func changeBotSettingsHome(environmentID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "changeBotSettingsHome")
    }
    func loadBotSettingsChannels() async throws -> SettingsBotChannelsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadBotSettingsChannels")
    }
    func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadBotSettingsConnectors")
    }
    func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setBotSettingsConnectorEnabled")
    }
    func performBotChannelOperation(_ operation: SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "performBotChannelOperation")
    }
    func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? {
        throw GoatCoreError.coreBindingNotAttached(operation: "performSettingsConnectorAction")
    }

    func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadSettingsBotModels")
    }
    func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotModel")
    }
    func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotFallbacks")
    }
    func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotRouting")
    }


    func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadSettingsBotProactive")
    }
    func saveSettingsBotProactive(environmentID: String, settings: SettingsBotProactiveSettings) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "saveSettingsBotProactive")
    }
    func runSettingsBotProactive(environmentID: String) async throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "runSettingsBotProactive")
    }
    func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotProactiveDiscordToken")
    }
    func unmuteSettingsBotProactiveSource(environmentID: String, kind: String, sourceID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "unmuteSettingsBotProactiveSource")
    }


    func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadBotProfileSettings")
    }
    func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "renameBotProfile")
    }
    func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setBotProfileArchived")
    }
    func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resetSettingsBotMemory")
    }
    func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resetSettingsBotSession")
    }
    func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "setSettingsBotMemoryIsolation")
    }
    func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "uploadSettingsBotAvatar")
    }
    func updateSettingsBotProfile(environmentID: String, botID: String, name: String, avatarImageURL: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateSettingsBotProfile")
    }
    func generateSettingsBotAvatar(environmentID: String, prompt: String, model: String?) async throws -> SettingsBotAvatarCandidate {
        throw GoatCoreError.coreBindingNotAttached(operation: "generateSettingsBotAvatar")
    }
    func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String {
        throw GoatCoreError.coreBindingNotAttached(operation: "adoptSettingsBotAvatar")
    }
    func saveSettingsBotProfile(environmentID: String, botID: String, update: SettingsBotProfileUpdate) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "saveSettingsBotProfile")
    }
    func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "createBotProfile")
    }
    func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadSettingsBotAvatar")
    }

}
