import SwiftUI

/// RN: SettingsGoatBotRouteScreen.tsx:221-268.
struct SettingsBotAlertsSection: View {
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var model: SettingsBotAlertsModel

    var body: some View {
        ForEach(model.computers) { computer in
            Section(GoatL10n.sourceText("Bot alerts on \(computer.label)", locale: copyLocale)) {
                ForEach(SettingsBotAlertChoice.allCases, id: \.self) { choice in
                    Button {
                        Task { await model.select(choice, computerID: computer.id) }
                    } label: {
                        HStack {
                            Text(choice.label)
                            Spacer()
                            if computer.alerts == choice { Image(systemName: "checkmark") }
                        }
                    }
                    .disabled(!computer.writable || model.savingID != nil)
                }
            }
        }
        if let error = model.error {
            Section {
                Text(SettingsBotSentence.text(error, locale: copyLocale))
                Button(GoatL10n.sourceText("Try again", locale: copyLocale)) { Task { await model.refresh() } }
            }
        }
    }
}
