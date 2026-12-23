import SwiftUI

/// Notifications. RN SettingsNotificationsRouteScreen.tsx:7-19, GoatBotLocalNotificationsSettings.tsx,
/// HostNotificationSettingsSection.tsx. Navigation stays on this page; system settings leave through the closure.
public struct SettingsNotificationsPage: View {
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsNotificationsViewModel

    public init(model: SettingsNotificationsViewModel) {
        self.model = model
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsDeviceList(sections: model.sections(locale: effectiveLocale)) { id in
            Task { await model.perform(id) }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsNotifications.localizedTitle(locale: effectiveLocale))
        .settingsDeviceAlert(model.alert, dismiss: { model.dismissAlert() }, accept: { shown in Task { await model.acceptAlert(shown) } })
        .task { await model.load() }
        // RN refreshes notification permission on AppState "active" when returning from iOS System Settings.
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                Task { await model.refreshPermission() }
            }
        }
    }
}
