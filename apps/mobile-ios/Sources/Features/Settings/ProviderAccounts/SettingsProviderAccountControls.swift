import SwiftUI

/// Edit and remove for one account (ProviderInstanceCard.tsx).
struct SettingsProviderAccountControls: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var model: SettingsProviderAccountControlsModel
    @State private var confirmsRemoval = false
    let environment: SettingsProviderEnvironment
    let provider: SettingsProviderAccount
    @MainActor init(environment: SettingsProviderEnvironment, provider: SettingsProviderAccount,
                    client: any GoatCoreClientProtocol, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.provider = provider
        _model = State(initialValue: SettingsProviderAccountControlsModel(environment: environment, instanceID: provider.instanceID,
            source: SettingsProviderConfigurationClient(client: client), onChange: onChange))
    }
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func copy(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText) -> String { ProviderAccountL10n.text(en, ko, locale: copyLocale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.opened != nil {
                TextField(copy("Account name", "계정 이름"), text: $model.name).autocorrectionDisabled().disabled(model.pending)
                if model.hasConfigFolder {
                    TextField(copy("Claude config folder", "Claude 설정 폴더"), text: $model.directory).providerUncorrectedInput().disabled(model.pending)
                    if model.keepsHiddenFolder {
                        Text(copy("A folder is set on the computer. Leave this empty to keep it.", "컴퓨터에 폴더가 설정되어 있습니다. 비워 두면 그대로 유지됩니다."))
                            .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                if !provider.hasHostAccent {
                    SettingsProviderAccentPicker(selection: $model.accentColor).disabled(model.pending)
                }
                HStack {
                    Button(GoatL10n.string(.actionCancel, locale: copyLocale)) { model.cancelEditing() }.disabled(model.pending)
                    Button(copy("Save", "저장")) { Task { await model.saveEdit() } }.disabled(!model.enabled)
                }
            } else {
                HStack {
                    Button(copy("Edit account", "계정 편집")) { model.beginEditing() }.disabled(!model.enabled)
                    if SettingsProviderAccountPlan.canRemove(instanceID: provider.instanceID, driver: provider.driver) {
                        Button(copy("Remove account", "계정 제거"), role: .destructive) {
                            model.requestRemoval(); confirmsRemoval = model.removalConfirmationPresented
                        }.disabled(!model.canRemove)
                    }
                }
            }
            if let error = model.errorMessage { SettingsProviderErrorLine(text: error) }
        }
        .buttonStyle(.settingsRowAction)
        .onChange(of: environment) { _, updated in model.updateEnvironment(updated) }
        .alert(removalTitle, isPresented: $confirmsRemoval) {
            Button(copy("Remove", "제거"), role: .destructive) { Task { await model.confirmRemoval() } }
            Button(GoatL10n.string(.actionCancel, locale: copyLocale), role: .cancel) { model.cancelRemoval() }
        } message: {
            Text(copy("GOAT removes this account and the sign-in it keeps for it on the computer. A config folder you set yourself stays.",
                      "컴퓨터에서 이 계정과 GOAT가 보관한 로그인 정보를 제거합니다. 직접 지정한 설정 폴더는 그대로 남습니다."))
        }
    }

    private var removalTitle: String {
        let name = SettingsProviderAccountsSelection.displayName(
            driver: provider.driver, instanceID: provider.instanceID, displayName: provider.displayName, modelRoute: nil
        )
        return ProviderAccountL10n.text("Remove \(name)?", "\(name) 계정을 제거할까요?", locale: copyLocale)
    }
}

/// "Add account": provider, name, colour, and an optional config folder for Claude (AddProviderInstanceDialog.tsx).
struct SettingsAddProviderAccount: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var model: SettingsAddProviderAccountModel
    let environment: SettingsProviderEnvironment
    @MainActor init(environment: SettingsProviderEnvironment, client: any GoatCoreClientProtocol,
                    onCreated: @escaping @MainActor (String) -> Void, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment
        _model = State(initialValue: SettingsAddProviderAccountModel(
            environment: environment, driver: SettingsProviderAccountPlan.drivers(in: environment)[0],
            source: SettingsProviderConfigurationClient(client: client), onCreated: onCreated, onChange: onChange))
    }
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func copy(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText) -> String { ProviderAccountL10n.text(en, ko, locale: copyLocale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if model.adding {
                Picker(copy("Provider", "공급자"), selection: $model.driver) {
                    ForEach(model.drivers, id: \.self) { Text(ProviderAccountIdentity.driverName($0) ?? $0).tag($0) }
                }
                .disabled(model.pending)
                TextField(copy("Name, e.g. Work", "이름 (예: 회사)"), text: $model.name).autocorrectionDisabled()
                    .accessibilityLabel(copy("Account name", "계정 이름")).disabled(model.pending)
                SettingsProviderAccentPicker(selection: $model.accentColor).disabled(model.pending)
                if model.hasConfigFolder {
                    TextField(copy("Config folder (optional), e.g. ~/.claude-work", "설정 폴더 (선택, 예: ~/.claude-work)"), text: $model.directory)
                        .providerUncorrectedInput().accessibilityLabel(copy("Claude config folder", "Claude 설정 폴더")).disabled(model.pending)
                }
                Text(copy("Next, sign in to the new account.", "다음 단계에서 새 계정에 로그인합니다."))
                    .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                if let error = model.errorMessage { SettingsProviderErrorLine(text: error) }
                HStack {
                    Button(GoatL10n.string(.actionCancel, locale: copyLocale)) { model.cancel() }.disabled(model.pending)
                    Button(copy("Add", "추가")) { Task { await model.save() } }.disabled(!model.enabled)
                }.buttonStyle(.settingsRowAction)
            } else {
                Button { model.adding = true } label: {
                    Label { VStack(alignment: .leading) {
                        Text(copy("Add another account", "다른 계정 추가"))
                        Text(copy("Codex, Claude, Antigravity, Grok or Cursor, each with its own sign-in and limits.",
                                  "Codex, Claude, Antigravity, Grok, Cursor 계정을 각각의 로그인과 한도로 추가합니다."))
                            .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    } } icon: { Image(systemName: "plus") }
                }.disabled(!model.enabled)
            }
        }
        .onChange(of: environment) { _, updated in model.updateEnvironment(updated) }
    }
}
