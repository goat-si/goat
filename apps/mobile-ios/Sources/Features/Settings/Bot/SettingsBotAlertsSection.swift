import SwiftUI

/// RN: SettingsGoatBotRouteScreen.tsx:221-268.
struct SettingsBotAlertsSection: View {
    @Bindable var model: SettingsBotAlertsModel

    var body: some View {
        ForEach(model.computers) { computer in
            Section(GoatL10n.sourceText("Bot alerts on \(computer.label)")) {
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
                Text(error)
                Button(GoatL10n.sourceText("Try again")) { Task { await model.refresh() } }
            }
        }
    }
}
