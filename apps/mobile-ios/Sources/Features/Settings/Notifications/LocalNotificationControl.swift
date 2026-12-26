import Foundation
#if os(iOS)
import UIKit
#endif
#if canImport(UserNotifications)
import UserNotifications
#endif

public enum LocalNotificationRequestOutcome: Equatable, Sendable {
    case granted
    case denied
    case failed
    case unsupported
}

/// The Settings test alert identity (settingsTestNotification.ts).
public enum SettingsTestNotification {
    public static let identifier = "goat-test-notification"
    public static let kind = "goat-test"
    public static let title = "GOAT test notification"
    public static let body = "Alerts from your computers will look like this."
}

/// Permission, the system prompt, and the test alert. Tests pass a double. Production is iOS-only.
@MainActor
public protocol LocalNotificationControlling: AnyObject {
    func currentPermission() async -> SettingsNotificationPermission
    func requestPermission() async -> LocalNotificationRequestOutcome
    func sendTestNotification() async -> Bool
}

#if os(iOS) && canImport(UserNotifications)
public final class SystemLocalNotificationCenter: LocalNotificationControlling {
    private let center: UNUserNotificationCenter
    private let registerForRemoteNotifications: @MainActor () -> Void

    public init(
        center: UNUserNotificationCenter = .current(),
        registerForRemoteNotifications: @escaping @MainActor () -> Void = {
            UIApplication.shared.registerForRemoteNotifications()
        }
    ) {
        self.center = center
        self.registerForRemoteNotifications = registerForRemoteNotifications
    }

    public func currentPermission() async -> SettingsNotificationPermission {
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined: .undetermined
        case .denied: .disabled
        case .authorized, .provisional, .ephemeral: .enabled
        @unknown default: .unsupported
        }
    }

    /// RN requestAgentNotificationPermission: already granted stays granted, a denied status is not asked again.
    /// Triggers APNs remote notification registration immediately once permission is granted so cold-start
    /// `.notDetermined` installs receive their APNs device token without requiring a relaunch.
    public func requestPermission() async -> LocalNotificationRequestOutcome {
        switch await currentPermission() {
        case .enabled:
            registerForRemoteNotifications()
            return .granted
        case .disabled:
            return .denied
        case .unsupported:
            return .unsupported
        case .checking, .undetermined:
            break
        }
        do {
            let granted = try await center.requestAuthorization(options: [.alert, .badge, .sound])
            if granted {
                registerForRemoteNotifications()
                return .granted
            }
            return .denied
        } catch {
            return .failed
        }
    }

    public func sendTestNotification() async -> Bool {
        let content = UNMutableNotificationContent()
        content.title = GoatL10n.sourceText("GOAT test notification")
        content.body = GoatL10n.sourceText("Alerts from your computers will look like this.")
        content.userInfo = ["kind": SettingsTestNotification.kind]
        let request = UNNotificationRequest(identifier: SettingsTestNotification.identifier, content: content, trigger: nil)
        do {
            try await center.add(request)
            return true
        } catch {
            return false
        }
    }
}
#endif

public enum SystemNotificationSettingsOpener {
    @MainActor
    public static func open() {
        #if os(iOS)
        guard let url = URL(string: UIApplication.openSettingsURLString) else { return }
        UIApplication.shared.open(url)
        #endif
    }
}
