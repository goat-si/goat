import Foundation

/// Settings > Notifications and Settings > Threads host settings, gated like #6766's Media and routine forwards: each
/// call waits for the keychain cutover before it touches the underlying client.
extension CutoverGatedGoatCoreClient {
    // MARK: - Host notification settings (Settings lane)

    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        try await ensureCutoverAllowed(operation: "loading notification settings")
        return try await underlying.loadHostNotificationSettings(environmentID: environmentID)
    }

    public func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings {
        try await ensureCutoverAllowed(operation: "updating notification settings")
        return try await underlying.updateHostNotificationSettings(environmentID: environmentID, settings: settings)
    }

    // MARK: - Thread settings (Settings lane)

    public func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        try await ensureCutoverAllowed(operation: "loading thread settings")
        return try await underlying.loadThreadServerSettings(environmentID: environmentID)
    }

    public func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        try await ensureCutoverAllowed(operation: "updating thread settings")
        try await underlying.updateThreadServerSettings(environmentID: environmentID, patch: patch)
    }
}
