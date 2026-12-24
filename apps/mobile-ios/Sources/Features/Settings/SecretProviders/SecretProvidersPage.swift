import SwiftUI

/// Settings > Machines > a machine > 1Password accounts.
struct SecretProvidersPage: View {
    private enum Editing: Identifiable {
        case new, existing(OnePasswordAccount)
        var id: String {
            switch self {
            case .new: "+"
            case .existing(let account): account.id
            }
        }
    }

    @Bindable var model: SecretProvidersViewModel
    @State private var editing: Editing?

    var body: some View {
        SettingsInsetList(title: SecretProvidersL10n.title) {
            SecretProvidersList(model: model, onAdd: { open(.new) }, onEdit: { open(.existing($0)) })
        }
        .task { await model.load() }
        .refreshable { await model.load() }
        .sheet(item: $editing) { item in
            switch item {
            case .new: SecretProviderEditor(model: model, account: nil)
            case .existing(let account): SecretProviderEditor(model: model, account: account)
            }
        }
    }

    private func open(_ item: Editing) {
        model.clearProblem()
        editing = item
    }
}

struct SecretProvidersList: View {
    @Environment(\.goatPalette) private var palette
    let model: SecretProvidersViewModel
    let onAdd: () -> Void
    let onEdit: (OnePasswordAccount) -> Void

    var body: some View {
        switch model.phase {
        case .loading:
            Section { ProgressView().frame(maxWidth: .infinity).listRowBackground(palette.card.color) }
        case .unavailable(let problem):
            Section {
                Text(SecretProvidersL10n.problem(problem, machine: model.machine))
                    .goatFont(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
                SettingsMachineActionRow(title: SecretProvidersL10n.retry, systemImage: "arrow.clockwise", accessibilityLabel: SecretProvidersL10n.retry) {
                    Task { await model.load() }
                }
                .listRowBackground(palette.card.color)
            }
        case .ready:
            Section {
                if model.accounts.isEmpty {
                    Text(SecretProvidersL10n.empty(model.machine))
                        .goatFont(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
                ForEach(model.accounts) { account in
                    Button { onEdit(account) } label: { row(account) }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.card.color)
                }
                SettingsMachineActionRow(title: SecretProvidersL10n.add, systemImage: "plus", accessibilityLabel: SecretProvidersL10n.add, action: onAdd)
                    .listRowBackground(palette.card.color)
            } header: {
                Text(model.machine).goatFont(.caption, emphasized: true).foregroundStyle(palette.foregroundMuted.color).textCase(nil)
            } footer: {
                Text(SecretProvidersL10n.intro).goatFont(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    private func row(_ account: OnePasswordAccount) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(account.title).goatFont(.body).foregroundStyle(palette.foreground.color)
                Text([account.account, account.vault].compactMap { $0 }.joined(separator: " · "))
                    .goatFont(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer(minLength: 8)
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }
}

/// Adds an account, or changes, tests and removes one.
struct SecretProviderEditor: View {
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: SecretProvidersViewModel
    let account: OnePasswordAccount?
    @State private var draft: OnePasswordAccount
    @State private var asksRemoval = false

    init(model: SecretProvidersViewModel, account: OnePasswordAccount?) {
        self.model = model
        self.account = account
        _draft = State(initialValue: account ?? OnePasswordAccount(id: "", account: ""))
    }

    var body: some View {
        NavigationStack {
            SettingsInsetList(title: account == nil ? SecretProvidersL10n.add : SecretProvidersL10n.edit) {
                SecretProviderEditorFields(model: model, account: account, draft: $draft, onRemove: { asksRemoval = true })
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(SecretProvidersL10n.cancel) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(SecretProvidersL10n.save) { Task { if await model.save(draft.trimmed) { dismiss() } } }
                        .disabled(model.isSaving || draft.trimmed.id.isEmpty || draft.trimmed.account.isEmpty || draft.trimmed == account)
                }
            }
        }
        .task { if let account { await model.loadUses(of: account) } }
        .alert(account.map(SecretProvidersL10n.removeTitle) ?? "", isPresented: $asksRemoval) {
            Button(SecretProvidersL10n.cancel, role: .cancel) {}
            Button(SecretProvidersL10n.remove, role: .destructive) { remove(confirmed: false) }
        } message: {
            Text(SecretProvidersL10n.removeMessage([]))
        }
        .alert(account.map(SecretProvidersL10n.removeTitle) ?? "", isPresented: Binding(get: { model.pendingRemoval != nil }, set: { if !$0 { model.pendingRemoval = nil } }),
               presenting: model.pendingRemoval) { _ in
            Button(SecretProvidersL10n.cancel, role: .cancel) {}
            Button(SecretProvidersL10n.removeAnyway, role: .destructive) { remove(confirmed: true) }
        } message: { Text(SecretProvidersL10n.removeMessage($0.uses)) }
    }

    private func remove(confirmed: Bool) {
        guard let account else { return }
        Task { if await model.remove(account, inUseConfirmed: confirmed) { dismiss() } }
    }
}

struct SecretProviderEditorFields: View {
    @Environment(\.goatPalette) private var palette
    let model: SecretProvidersViewModel
    let account: OnePasswordAccount?
    @Binding var draft: OnePasswordAccount
    let onRemove: () -> Void

    var body: some View {
        Section {
            if account == nil { field(SecretProvidersL10n.idField, $draft.id) }
            field(SecretProvidersL10n.accountField, $draft.account)
            field(SecretProvidersL10n.labelField, optional(\.label), isCode: false)
            field(SecretProvidersL10n.vaultField, optional(\.vault), isCode: false)
        } footer: {
            VStack(alignment: .leading, spacing: 6) {
                if account == nil { Text(SecretProvidersL10n.idHint).foregroundStyle(palette.foregroundMuted.color) }
                if let problem = model.problem {
                    Text(SecretProvidersL10n.problem(problem, machine: model.machine)).foregroundStyle(palette.danger.color)
                }
            }
            .goatFont(.caption)
        }
        .listRowBackground(palette.card.color)
        if let account {
            Section {
                SettingsMachineActionRow(title: SecretProvidersL10n.test, systemImage: "checkmark.shield", accessibilityLabel: SecretProvidersL10n.test) {
                    Task { await model.test(account) }
                }
                .disabled(model.testingID != nil || model.isSaving)
            } footer: {
                if model.testingID == account.id {
                    Text(SecretProvidersL10n.testing).goatFont(.caption).foregroundStyle(palette.foregroundMuted.color)
                } else if let result = model.tests[account.id] {
                    Text(SecretProvidersL10n.test(result)).goatFont(.caption)
                        .foregroundStyle((result == .ok ? palette.foregroundMuted : palette.danger).color)
                }
            }
            .listRowBackground(palette.card.color)
            if let uses = model.uses[account.id] {
                Section {
                    if uses.isEmpty { Text(SecretProvidersL10n.unused).foregroundStyle(palette.foregroundMuted.color) }
                    ForEach(uses, id: \.self) { Text(SecretProvidersL10n.use($0)).foregroundStyle(palette.foreground.color) }
                } header: {
                    Text(SecretProvidersL10n.usedBy).goatFont(.caption, emphasized: true).foregroundStyle(palette.foregroundMuted.color).textCase(nil)
                }
                .goatFont(.body)
                .listRowBackground(palette.card.color)
            }
            Section {
                SettingsMachineActionRow(title: SecretProvidersL10n.remove, systemImage: "trash", destructive: true,
                                         accessibilityLabel: SecretProvidersL10n.remove, action: onRemove)
                    .disabled(model.isSaving)
            }
            .listRowBackground(palette.card.color)
        }
    }

    private func optional(_ path: WritableKeyPath<OnePasswordAccount, String?>) -> Binding<String> {
        Binding(get: { draft[keyPath: path] ?? "" }, set: { draft[keyPath: path] = $0.isEmpty ? nil : $0 })
    }

    private func field(_ title: String, _ text: Binding<String>, isCode: Bool = true) -> some View {
        // The name stays above the field: once filled in, "Work" and "Dev" alone would not say what they are.
        VStack(alignment: .leading, spacing: 2) {
            Text(title).goatFont(.caption).foregroundStyle(palette.foregroundMuted.color).accessibilityHidden(true)
            TextField(title, text: text, prompt: Text(""))
                .goatFont(.body)
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(isCode ? .never : .sentences)
                .keyboardType(isCode ? .asciiCapable : .default)
                #endif
        }
    }
}

extension OnePasswordAccount {
    var trimmed: OnePasswordAccount {
        func clean(_ text: String?) -> String? {
            let text = text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return text.isEmpty ? nil : text
        }
        return OnePasswordAccount(id: clean(id) ?? "", label: clean(label), account: clean(account) ?? "", vault: clean(vault))
    }
}

extension SettingsPageDestinations {
    @MainActor static func secretProvidersBuilder(_ context: SettingsPageContext) -> Builder {
        { request, _ in
            let id = request.params["environmentId"] ?? "", client = context.client
            let machine = context.machines().first { $0.id == id }?.label ?? SecretVaultL10n.pick("이 컴퓨터", "This computer")
            return AnyView(SettingsStatefulPage(SecretProvidersViewModel(machine: machine) { call in
                guard let providers = client as? any SecretProvidersClient else { throw SecretProvidersProblem.notSupported }
                return try await providers.secretProviders(call, at: .machine(id))
            }) { SecretProvidersPage(model: $0) })
        }
    }
}
