import Foundation

extension PreviewGoatCoreClient {
    public func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        try checkForcedError()
        return lock.withLock {
            .init(environmentID: environmentID, botID: "main", connected: true, writable: true,
                  selected: previewBotSelectedModel, choices: [previewBotSelectedModel],
                  backupsSupported: true, fallbacks: previewBotFallbacks,
                  sessionRouting: previewBotSessionRouting, autoPlacement: previewBotAutoPlacement, settingsWritable: true)
        }
    }
    public func setSettingsBotModel(environmentID: String, botID: String, selection: SettingsBotModelChoice) async throws {
        try checkForcedError()
        lock.withLock { previewBotSelectedModel = selection }
    }
    public func setSettingsBotFallbacks(environmentID: String, botID: String, fallbacks: [SettingsBotFallback]) async throws {
        try checkForcedError()
        lock.withLock { previewBotFallbacks = fallbacks }
    }
    public func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        try checkForcedError()
        lock.withLock {
            switch update {
            case .sessionRouting(let value): previewBotSessionRouting = value
            case .autoPlacement(let value): previewBotAutoPlacement = value
            }
        }
    }
}
