import SwiftUI

/// Picks the model new threads of the project start with.
struct SettingsProjectModelSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let model: SettingsProjectEditingModel
    let member: SettingsProjectOverviewMember
    @State private var query = ""

    private var selected: SettingsProjectModelSelection? { model.record(for: member)?.defaultModel }

    /// One group per account, so the same model of two accounts is never one row twice.
    private var groups: [(provider: String, title: String, models: [ComposerModelOption])] {
        let needle = query.trimmedNonEmpty
        let options = model.selectableModels(for: member)
        var order: [String] = [], byProvider: [String: [ComposerModelOption]] = [:]
        for option in options {
            if let needle, ![option.displayName, option.id, option.providerLabel].contains(where: { $0.localizedCaseInsensitiveContains(needle) }) { continue }
            if byProvider[option.providerKey] == nil { order.append(option.providerKey) }
            byProvider[option.providerKey, default: []].append(option)
        }
        let accounts = ComposerPickerState(models: options, config: ComposerConfiguration())
        return order.map { key in
            let account = byProvider[key]?.first.map(ComposerProviderAccount.init(model:))
            return (key, account.map { accounts.namesAccount($0) ? $0.fullLabel : $0.name } ?? key, byProvider[key] ?? [])
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if let error = model.errors[member.id] {
                    Section { SettingsSectionErrorBanner(text: error) }
                }
                if query.trimmedNonEmpty == nil {
                    Section { row(SettingsProjectEditL10n.automatic, isSelected: selected == nil) { save(nil) } }
                }
                ForEach(groups, id: \.provider) { group in
                    Section(group.title) {
                        ForEach(group.models, id: \.selectionKey) { option in
                            let isSelected = selected?.model == option.id && selected?.instanceID == option.providerInstanceID
                            row(option.displayName, isSelected: isSelected) {
                                guard let instance = option.providerInstanceID, !isSelected else { return dismiss() }
                                save(SettingsProjectModelSelection(instanceID: instance, model: option.id))
                            }
                        }
                    }
                }
                if groups.isEmpty, query.trimmedNonEmpty != nil {
                    Section { Text(SettingsProjectEditL10n.noModels).foregroundStyle(palette.foregroundMuted.color) }
                }
            }
            .searchable(text: $query, prompt: SettingsProjectEditL10n.searchModels)
            .disabled(model.isSaving(member))
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(SettingsProjectEditL10n.chooseModel)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(SettingsProjectEditL10n.cancel) { dismiss() } }
            }
        }
        .onAppear { model.clearError(member) }
    }

    private func row(_ title: String, isSelected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title).foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                if isSelected { Image(systemName: "checkmark").foregroundStyle(palette.icon.color).accessibilityHidden(true) }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private func save(_ selection: SettingsProjectModelSelection?) {
        Task { if await model.save(.defaultModel(selection), member: member) { dismiss() } }
    }
}

/// Picks a folder on the project's computer: a new member folder, or the project's own.
struct SettingsProjectFolderSheet: View {
    enum Purpose: String { case addMember, projectFolder }

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let model: SettingsProjectEditingModel
    let member: SettingsProjectOverviewMember
    let purpose: Purpose
    @State private var browser: ProjectFolderBrowserViewModel
    @State private var path: String

    init(model: SettingsProjectEditingModel, member: SettingsProjectOverviewMember, environment: SettingsProjectOverviewEnvironment, purpose: Purpose) {
        self.model = model
        self.member = member
        self.purpose = purpose
        _browser = State(initialValue: model.folderBrowser(for: member, environment: environment))
        let own = model.record(for: member)?.workspaceRoot ?? member.workspaceRoot
        _path = State(initialValue: SettingsProjectEditingModel.browseStart(own, parent: purpose == .addMember))
    }

    var body: some View {
        NavigationStack {
            Form {
                if let error = model.errors[member.id] {
                    Section { SettingsSectionErrorBanner(text: error) }
                }
                Section(SettingsProjectEditL10n.folderPath) {
                    TextField(SettingsProjectEditL10n.folderPath, text: $path).settingsProjectCodeInput()
                }
                ProjectFolderBrowserSection(viewModel: browser, path: $path)
            }
            .disabled(model.isSaving(member))
            .projectNewFolderSheet(browser, path: $path)
            .settingsProjectSheet(
                purpose == .addMember ? SettingsProjectEditL10n.addFolder : SettingsProjectEditL10n.changeFolder, palette: palette,
                saving: model.isSaving(member), canSave: path.trimmedNonEmpty != nil, saveTitle: SettingsProjectEditL10n.useFolder
            ) {
                Task {
                    let saved = purpose == .addMember
                        ? await model.addFolder(path, member: member) : await model.changeProjectFolder(path, member: member)
                    if saved { dismiss() }
                }
            }
        }
        .onAppear { model.clearError(member) }
    }
}
