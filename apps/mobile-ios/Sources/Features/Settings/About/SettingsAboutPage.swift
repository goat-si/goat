import SwiftUI

/// About GOAT 2. RN SettingsAboutRouteScreen.tsx:33-198. Legal is a route the shell presents full screen.
public struct SettingsAboutPage: View {
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsAboutViewModel

    public init(model: SettingsAboutViewModel) { self.model = model }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsDeviceList(sections: model.sections(locale: effectiveLocale)) { id in
            Task { await model.perform(id) }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsAbout.localizedTitle(locale: effectiveLocale))
        .settingsDeviceAlert(model.alert, dismiss: { model.dismissAlert() }, accept: { _ in Task { await model.acceptAlert() } })
    }
}
