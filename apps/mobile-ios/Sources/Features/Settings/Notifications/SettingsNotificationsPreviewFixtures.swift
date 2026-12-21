#if DEBUG
import Foundation

/// Preview and evidence fixtures only. Production passes a real notification center and a nil host service.
public enum SettingsNotificationsPreviewFixtures {
    @MainActor
    public static func populated() -> SettingsNotificationsViewModel {
        SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: FixedLocal(.enabled),
            hostSettings: PopulatedHost(),
            timeZone: { "Asia/Seoul" },
            onOpenSystemSettings: {}
        )
    }

    @MainActor
    public static func denied() -> SettingsNotificationsViewModel {
        SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: FixedLocal(.disabled),
            hostSettings: nil,
            onOpenSystemSettings: {}
        )
    }

    @MainActor
    private final class FixedLocal: LocalNotificationControlling {
        let permission: SettingsNotificationPermission
        init(_ permission: SettingsNotificationPermission) { self.permission = permission }
        func currentPermission() async -> SettingsNotificationPermission { permission }
        func requestPermission() async -> LocalNotificationRequestOutcome { .granted }
        func sendTestNotification() async -> Bool { true }
    }

    @MainActor
    private final class PopulatedHost: HostNotificationSettingsServing {
        func read() async -> HostNotificationSettingsSnapshot? {
            var settings = HostNotificationSettings()
            settings.quietHours = HostQuietHours(enabled: true, start: "22:00", end: "08:00", timezone: "Asia/Seoul")
            return HostNotificationSettingsSnapshot(settings: settings, canWrite: true)
        }
        func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate { .saved(settings) }
    }
}
#endif
