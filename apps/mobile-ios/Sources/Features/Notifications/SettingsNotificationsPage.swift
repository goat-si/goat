import SwiftUI

/// Notifications. RN SettingsNotificationsRouteScreen.tsx:7-19, GoatBotLocalNotificationsSettings.tsx,
/// HostNotificationSettingsSection.tsx. Navigation stays on this page; system settings leave through the closure.
public struct SettingsNotificationsPage: View {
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
    }
}
