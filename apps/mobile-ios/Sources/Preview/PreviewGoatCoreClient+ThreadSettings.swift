import Foundation

/// Preview fixtures for the computers' thread settings (keeper demo walks); never a live fallback.
final class PreviewThreadSettingsBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var byEnvironment: [String: SettingsThreadServerSettings] = [:]
    private static let initial = SettingsThreadServerSettings(autoResumeLimitedThreads: false, snoozeLimitedThreads: false,
                                                              autoSettleOnMerge: true, autoSettleAfterDays: 7, canWrite: true)
    func read(_ id: String) -> SettingsThreadServerSettings { lock.withLock { byEnvironment[id] ?? Self.initial } }
    func apply(_ patch: SettingsThreadServerSettingsPatch, to id: String) {
        lock.withLock { byEnvironment[id] = patch.applied(to: byEnvironment[id] ?? Self.initial) }
    }
}

extension PreviewGoatCoreClient {
    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        threadSettings.read(environmentID)
    }
    public func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        threadSettings.apply(patch, to: environmentID)
    }
}
