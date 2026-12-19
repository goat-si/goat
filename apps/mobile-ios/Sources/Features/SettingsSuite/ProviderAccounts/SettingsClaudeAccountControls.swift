import SwiftUI

/// apps/mobile/src/features/settings/ClaudeAccountControls.tsx:104-185, origin/goat2.
struct SettingsClaudeAccountControls: View {
    @Environment(\.goatPalette) private var palette
    @State private var model: SettingsClaudeAccountControlsModel
    @State private var confirmsRemoval = false
    let environment: SettingsProviderEnvironment
    let provider: SettingsProviderAccount
    @MainActor init(environment: SettingsProviderEnvironment, provider: SettingsProviderAccount,
                    client: any GoatCoreClientProtocol, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.provider = provider
        _model = State(initialValue: SettingsClaudeAccountControlsModel(environment: environment, instanceID: provider.instanceID,
            source: SettingsProviderConfigurationClient(client: client), onChange: onChange))
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.opened != nil {
                TextField("Account name", text: $model.name).autocorrectionDisabled().disabled(model.pending)
                TextField("Claude config folder", text: $model.directory).providerUncorrectedInput().disabled(model.pending)
                HStack {
                    Button("Cancel") { model.cancelEditing() }.disabled(model.pending)
                    Button("Save") { Task { await model.saveEdit() } }.disabled(!model.enabled)
                }
            } else {
                HStack {
                    Button("Edit account") { model.beginEditing() }.disabled(!model.enabled)
                    if SettingsClaudeAccountPlan.canRemove(instanceID: provider.instanceID) {
                        Button("Remove account", role: .destructive) {
                            model.requestRemoval(); confirmsRemoval = model.removalConfirmationPresented
                        }.disabled(!model.canRemove)
                    }
                }
            }
            if let error = model.errorMessage { Text(error).foregroundStyle(palette.danger.color) }
        }
        .buttonStyle(.settingsRowAction)
        .onChange(of: environment) { _, updated in model.updateEnvironment(updated) }
        .alert("Remove \(provider.displayName ?? "Claude account")?", isPresented: $confirmsRemoval) {
            Button("Remove", role: .destructive) { Task { await model.confirmRemoval() } }
            Button("Cancel", role: .cancel) { model.cancelRemoval() }
        } message: { Text("The config folder and its sign-in stay on the environment.") }
    }
}

/// apps/mobile/src/features/settings/AddClaudeAccount.tsx:76-133, origin/goat2.
struct SettingsAddClaudeAccount: View {
    @Environment(\.goatPalette) private var palette
    @State private var model: SettingsAddClaudeAccountModel
    let environment: SettingsProviderEnvironment
    @MainActor init(environment: SettingsProviderEnvironment, client: any GoatCoreClientProtocol,
                    onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment
        _model = State(initialValue: SettingsAddClaudeAccountModel(environment: environment,
            source: SettingsProviderConfigurationClient(client: client), onChange: onChange))
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.adding {
                Text("Enter a Claude config folder on \(environment.label) that is already signed in.")
                    .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                TextField("Name, e.g. Work", text: $model.name).autocorrectionDisabled().accessibilityLabel("Account name").disabled(model.pending)
                TextField("Config folder, e.g. ~/.claude-work", text: $model.directory).providerUncorrectedInput().accessibilityLabel("Claude config folder").disabled(model.pending)
                if let error = model.errorMessage { Text(error).foregroundStyle(palette.danger.color) }
                HStack {
                    Button("Cancel") { model.adding = false }.disabled(model.pending)
                    Button("Add") { Task { await model.save() } }.disabled(!model.enabled)
                }.buttonStyle(.settingsRowAction)
            } else {
                Button { model.adding = true } label: {
                    Label { VStack(alignment: .leading) {
                        Text("Add Claude account")
                        Text("Use a Claude config folder already signed in on this environment.")
                            .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
                    } } icon: { Image(systemName: "plus") }
                }.disabled(!model.enabled)
            }
        }
        .onChange(of: environment) { _, updated in model.updateEnvironment(updated) }
    }
}
