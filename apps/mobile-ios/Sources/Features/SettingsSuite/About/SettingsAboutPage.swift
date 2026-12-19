import SwiftUI

/// About GOAT 2. RN SettingsAboutRouteScreen.tsx:33-198. Legal is a route the shell presents full screen.
public struct SettingsAboutPage: View {
    @Bindable private var model: SettingsAboutViewModel

    public init(model: SettingsAboutViewModel) { self.model = model }

    public var body: some View {
        SettingsDeviceList(sections: model.sections) { id in
            Task { await model.perform(id) }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsAbout.title)
        .settingsDeviceAlert(model.alert, dismiss: { model.dismissAlert() }, accept: { Task { await model.acceptAlert() } })
    }
}
