import SwiftUI

struct SettingsBotModelsHost: View {
    @State private var model: SettingsBotModelsModel
    init(makeModel: () -> SettingsBotModelsModel) { _model = State(initialValue: makeModel()) }
    var body: some View { SettingsBotModelsSection(model: model).task { await model.refresh() } }
}

// RN: SettingsGoatBotRouteScreen.tsx:775-824; MobileBackupModelsSection.tsx:76-195.
struct SettingsBotModelsSection: View {
    @Bindable var model: SettingsBotModelsModel
    @Environment(\.locale) private var locale
    @State private var pickerOpen = false
    @State private var backupOpen = false
    @State private var candidate: SettingsBotModelChoice?
    @State private var consentFrom: SettingsBotModelChoice?
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    var body: some View {
        if let snapshot = model.snapshot {
            let allowed = snapshot.connected && snapshot.writable && !model.busy
            let settingsAllowed = snapshot.connected && snapshot.settingsWritable && !model.busy
            if !snapshot.connected {
                Text(GoatL10n.sourceText("Last read from this computer, so these may be out of date. Changes need it connected."))
            }
            if let routing = snapshot.sessionRouting {
                Section(GoatL10n.sourceText("Messages")) {
                    Toggle(BotL10n.fastReplies(copyLocale), isOn: Binding(get: { routing != "session" },
                        set: { value in Task { await model.setSessionRouting(!value) } }))
                        .disabled(!settingsAllowed)
                    Text(BotL10n.fastRepliesDetail(copyLocale)).font(.footnote)
                }
            }
            if let placement = snapshot.autoPlacement {
                Section(GoatL10n.sourceText("Workers")) {
                    Toggle(GoatL10n.sourceText("Automatically choose a worker computer"), isOn: Binding(get: { placement },
                        set: { value in Task { await model.setAutoPlacement(value) } }))
                        .disabled(!settingsAllowed)
                    Text(GoatL10n.sourceText("Use connected SSH computers with the same repository and model, based on quota and active work. Instructions, notes and named skills go to the selected computer.")).font(.footnote)
                }
            }
            Section {
                DisclosureGroup(GoatL10n.sourceText("GOAT Bot model · \(snapshot.selected.label)"), isExpanded: $pickerOpen) {
                    ForEach(snapshot.choices) { choice in
                        Button { Task { await model.select(choice) }; pickerOpen = false } label: {
                            HStack { VStack(alignment: .leading) { Text(choice.label); Text(choice.providerLabel).font(.footnote) }
                                Spacer(); if choice.sameSelection(as: snapshot.selected) { Image(systemName: "checkmark") } }
                        }.disabled(!allowed)
                    }
                }.disabled(!allowed)
            } header: { Text(GoatL10n.sourceText("Model")) } footer: { Text(GoatL10n.sourceText("The model GOAT Bot uses when it looks into something itself.")) }
            Section {
                if snapshot.fallbacks.isEmpty { Text(GoatL10n.sourceText("Ask before switching")) }
                ForEach(Array(snapshot.fallbacks.enumerated()), id: \.element.selection.id) { index, fallback in
                    // MobileBackupModelsSection.tsx:144-162: order, then provider below, marked when it is another provider.
                    let row = SettingsBotBackupRow(index: index, fallback: fallback, selected: snapshot.selected)
                    Button { Task { await model.removeBackup(fallback.selection) } } label: {
                        Label {
                            VStack(alignment: .leading) { Text(row.title); Text(row.subtitle).font(.footnote) }
                        } icon: { Image(systemName: "cube") }
                    }
                    .disabled(!allowed || !snapshot.backupsSupported)
                }
                if snapshot.backupsSupported {
                    DisclosureGroup(GoatL10n.sourceText("Add a backup model"), isExpanded: $backupOpen) {
                        ForEach(snapshot.choices.filter { choice in
                            !choice.sameSelection(as: snapshot.selected) && !snapshot.fallbacks.contains { $0.selection.sameSelection(as: choice) }
                        }) { choice in
                            Button("\(choice.label) · \(choice.providerLabel)") {
                                backupOpen = false
                                if choice.instanceID == snapshot.selected.instanceID {
                                    Task { await model.addBackup(choice, consented: false) }
                                } else { consentFrom = snapshot.selected; candidate = choice }
                            }.disabled(!allowed || snapshot.fallbacks.count >= 4)
                        }
                    }.disabled(!allowed || snapshot.fallbacks.count >= 4)
                }
            } header: { Text(GoatL10n.sourceText("Backup models")) } footer: {
                Text(snapshot.backupsSupported ? GoatL10n.sourceText("Models GOAT Bot may use, in this order, when its own model can't run. Each reply says which model answered.") : GoatL10n.sourceText("This host can't keep backup models. Update GOAT on it to choose models GOAT Bot may use instead."))
            }
            .alert(GoatL10n.sourceText("Allow \(candidate?.providerLabel ?? "")?"), isPresented: Binding(
                get: { candidate != nil }, set: { if !$0 { candidate = nil } }
            )) {
                Button(GoatL10n.sourceText("Cancel"), role: .cancel) { candidate = nil; consentFrom = nil }
                Button(GoatL10n.sourceText("Allow")) {
                    if let choice = candidate, let from = consentFrom {
                        Task { await model.addBackup(choice, consented: true, consentFrom: from) }
                    }
                    candidate = nil
                    consentFrom = nil
                }
            } message: {
                let backup = candidate?.providerLabel ?? GoatL10n.sourceText("another provider")
                let current = consentFrom?.providerLabel ?? snapshot.selected.providerLabel
                Text(GoatL10n.sourceText("When GOAT Bot's model can't run, this conversation would go to \(backup) instead of \(current), and its data terms would apply. Until this host supports cross-provider replies, GOAT asks you instead of switching."))
            }
            if let error = model.error { Section { Text(error) } }
        } else if let error = model.error {
            Section { Text(error); Button(GoatL10n.sourceText("Try again")) { Task { await model.refresh() } } }
        } else {
            Section { ProgressView() }
        }
    }
}
