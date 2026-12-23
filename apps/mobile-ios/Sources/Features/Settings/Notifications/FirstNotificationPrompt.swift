import Foundation

/// The first system notification prompt (RN notificationPermissionPrompt.ts). The phone asks once, the first time a
/// paired computer is connected with the app in front and bot alerts on this device on. After that only Settings asks.
@MainActor
public final class FirstNotificationPrompt {
    /// The app's own prompt. There is no system center to ask outside iOS.
    static let app: FirstNotificationPrompt = {
        #if os(iOS) && canImport(UserNotifications)
        FirstNotificationPrompt(notifications: SystemLocalNotificationCenter())
        #else
        FirstNotificationPrompt(notifications: nil)
        #endif
    }()

    static let askedKey = "goat.notifications.permission-prompted"
    private let notifications: (any LocalNotificationControlling)?
    private let defaults: UserDefaults
    private var isAsking = false

    init(notifications: (any LocalNotificationControlling)?, defaults: UserDefaults = .standard) {
        self.notifications = notifications
        self.defaults = defaults
    }

    func askOnce() async {
        guard let notifications, !isAsking, !defaults.bool(forKey: Self.askedKey) else { return }
        isAsking = true
        defer { isAsking = false }
        guard await notifications.currentPermission() == .undetermined else { return }
        // Remembered before the prompt, so an app closed while it is up does not ask again.
        defaults.set(true, forKey: Self.askedKey)
        _ = await notifications.requestPermission()
    }
}

/// "Bot alerts on this device" as the saved document has it now. Alerts arrive off the main actor and can come before
/// the app has loaded its preferences, so this reads the storage itself. On unless the person turned it off.
enum PhoneAlertDeviceSwitch {
    static func isOn(storage: any SettingsPreferenceStorage = UserDefaultsPreferenceStorage()) -> Bool {
        let object = storage.loadData().flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        return SettingsPreferenceDocument(jsonObject: object ?? [:]).resolvedGoatBotLocalAlerts
    }
}
