import Foundation

public protocol SettingsBotProactivePatchSaving: Sendable {
    /// The settings as the computer last pushed them. It asks for nothing.
    func liveSettingsBotProactive(environmentID: String) async -> SettingsBotProactiveSettings?
    func saveSettingsBotProactive(
        environmentID: String,
        change: @escaping @MainActor (inout SettingsBotProactiveSettings) -> Void
    ) async throws
}

public protocol SettingsBotProactiveWorkMachineSaving: Sendable {
    func setSettingsBotProactiveWorkMachine(environmentID: String, machineID: String?) async throws
}

extension LiveGoatCoreClient: SettingsBotProactivePatchSaving {
    public func liveSettingsBotProactive(environmentID: String) async -> SettingsBotProactiveSettings? {
        frames.botSettings.snapshot(for: environmentID).proactiveSettings
    }

    public func saveSettingsBotProactive(
        environmentID: String,
        change: @escaping @MainActor (inout SettingsBotProactiveSettings) -> Void
    ) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to save proactive settings."
        )
        // The host replaces the whole object. Read and patch the live object immediately before encoding it.
        guard var current = frames.botSettings.snapshot(for: envID).proactiveSettings else {
            throw GoatCoreError.rpcFailure(message: "Couldn't load Proactive Bot settings. Try again.")
        }
        await change(&current)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "proactiveBot": LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(current),
            ]),
            clientRequestID: UUID().uuidString
        )
        frames.botSettings.updateLocalProactiveSettings(environmentID: envID, settings: current)
    }
}

extension DeferredLiveGoatCoreClient: SettingsBotProactivePatchSaving, SettingsBotProactiveWorkMachineSaving {}
extension CutoverGatedGoatCoreClient: SettingsBotProactivePatchSaving, SettingsBotProactiveWorkMachineSaving {}

extension MobileBotForwarding {
    public func liveSettingsBotProactive(environmentID: String) async -> SettingsBotProactiveSettings? {
        try? await mobileLiveClient(self).liveSettingsBotProactive(environmentID: environmentID)
    }

    public func saveSettingsBotProactive(
        environmentID: String,
        change: @escaping @MainActor (inout SettingsBotProactiveSettings) -> Void
    ) async throws {
        try await mobileLiveClient(self).saveSettingsBotProactive(environmentID: environmentID, change: change)
    }

    public func setSettingsBotProactiveWorkMachine(environmentID: String, machineID: String?) async throws {
        try await mobileLiveClient(self).setSettingsBotProactiveWorkMachine(environmentID: environmentID, machineID: machineID)
    }
}

extension LiveGoatCoreClient: SettingsBotProactiveWorkMachineSaving {}
