import SwiftUI

/// Notifications. RN SettingsNotificationsRouteScreen.tsx:7-19, GoatBotLocalNotificationsSettings.tsx,
/// HostNotificationSettingsSection.tsx. Navigation stays on this page; system settings leave through the closure.
public struct SettingsNotificationsPage: View {
    @Environment(\.scenePhase) private var scenePhase
    @Bindable private var model: SettingsNotificationsViewModel

    public init(model: SettingsNotificationsViewModel) {
        self.model = model
    }

    public var body: some View {
        SettingsDeviceList(sections: model.sections) { id in
            Task { await model.perform(id) }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsNotifications.title)
        .settingsDeviceAlert(model.alert, dismiss: { model.dismissAlert() }, accept: { Task { await model.acceptAlert() } })
        .task { await model.load() }
        // RN refreshes notification permission on AppState "active" when returning from iOS System Settings.
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                Task { await model.refreshPermission() }
            }
        }
    }
}
