import Foundation

/// Preview fixtures for the computer's notification settings (keeper demo walks); never a live fallback.
final class PreviewHostNotificationsBacking: @unchecked Sendable {
    private let lock = NSLock()
    private var settings: HostNotificationSettings = {
        var settings = HostNotificationSettings(agentScope: .allAgents)
        settings.quietHours = HostQuietHours(enabled: true, start: "22:00", end: "08:00", timezone: "Asia/Seoul")
        return settings
    }()
    func read() -> HostNotificationSettings { lock.withLock { settings } }
    func write(_ next: HostNotificationSettings) -> HostNotificationSettings { lock.withLock { settings = next; return next } }
}

extension PreviewGoatCoreClient {
    public func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        HostNotificationSettingsSnapshot(settings: hostNotifications.read(), canWrite: true)
    }
    public func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings {
        hostNotifications.write(settings)
    }
}
