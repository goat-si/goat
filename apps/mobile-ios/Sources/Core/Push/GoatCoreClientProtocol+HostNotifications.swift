import Foundation

/// Unattached clients fail honestly; Settings > Notifications then hides the computer's sections, as RN does until
/// goat2.notifications.get answers (HostNotificationSettingsSection.tsx:98-100).
public extension GoatCoreClientProtocol {
    func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadHostNotificationSettings")
    }
    func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateHostNotificationSettings")
    }
}
