import SwiftUI

/// Native Settings > Project overview page (RN `SettingsProjectOverviewRouteScreen.tsx:57-509`, `Stack.tsx:405`).
public struct SettingsProjectOverviewPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsProjectOverviewModel
    let scopeMenu: SettingsPageScopeSource
    @State private var confirmRemovalInFlight = false
    @State private var editSheet: SettingsProjectEditSheet?
    @State private var editRemoval: SettingsProjectEditRemoval?
    @State private var servers = ProjectServersPageModel()

    init(model: SettingsProjectOverviewModel, scopeMenu: SettingsPageScopeSource) {
        self.model = model
        self.scopeMenu = scopeMenu
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        SettingsInsetList(title: SettingsRouteName.settingsProjectOverview.localizedTitle(locale: effectiveLocale)) {
            if model.snapshot == nil && model.isLoading {
                Section {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text(GoatL10n.sourceText("Loading project overview…", locale: effectiveLocale))
                            .font(.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                }
            } else if model.snapshot == nil, let loadError = model.loadError {
                Section {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(GoatL10n.sourceText("Could not load project overview.", locale: effectiveLocale))
                            .font(.body.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        SettingsSectionErrorBanner(text: loadError)
                        Button(GoatL10n.sourceText("Try again", locale: effectiveLocale)) {
                            Task { await model.refresh() }
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(palette.groupedCard.color)
                }
            } else if model.selectedProjectKey == nil {
                Section {
                    Text(GoatL10n.sourceText("Choose a project with the filter above to manage its name, checkouts and removal.", locale: effectiveLocale))
                        .font(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                }
            } else if let group = model.selectedGroup, !model.selectedMembers.isEmpty {
                populatedSections(group: group, members: model.selectedMembers)
            } else {
                Section {
                    Text(GoatL10n.sourceText("This project has no checkout on the selected connected environments. Change the filter above.", locale: effectiveLocale))
                        .font(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.groupedCard.color)
                }
            }
        }
        .tint(palette.primary.color)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                SettingsScopeMenu(model: scopeMenu)
            }
        }
        .task {
            if model.snapshot == nil && model.loadError == nil {
                await model.refresh()
            }
        }
        .onChange(of: model.scopeIdentity) { _, _ in
            model.syncScopeIdentity()
            Task { await model.loadActionsFilesForSelectedMembers() }
        }
        .task(id: model.editableMembers.map(\.id)) { await model.editing.load(model.editableMembers) }
        .modifier(SettingsProjectEditPresentation(model: model, sheet: $editSheet, removal: $editRemoval))
        .modifier(ProjectServersPresentation(overview: model, servers: servers))
        .onAppear { model.setPageFocused(true) }
        .onDisappear { model.setPageFocused(false) }
        .alert(alertTitle, isPresented: alertPresented) {
            alertActions
        } message: {
            Text(alertMessage)
        }
    }

    @ViewBuilder
    private func populatedSections(
        group: SettingsProjectOverviewGroup,
        members: [SettingsProjectOverviewMember]
    ) -> some View {
        headerSection(displayName: model.displayName, checkoutCount: members.count)
        projectSection(displayName: model.displayName)
        if model.canOrganize {
            organizeSection(group: group)
        }
        checkoutsSection(members: members)
        SettingsProjectEditSections(model: model, sheet: $editSheet, removal: $editRemoval)
        SettingsProjectOverviewActionsSection(model: model, sheet: $editSheet, removal: $editRemoval)
        ProjectServersSections(servers: servers)
        dangerSection(checkoutCount: members.count)
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:329-348.
    private func headerSection(displayName: String, checkoutCount: Int) -> some View {
        Section {
            HStack(spacing: 14) {
                SettingsProjectIconTile(icon: projectIcon, title: displayName)

                VStack(alignment: .leading, spacing: 2) {
                    Text(displayName)
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(2)
                    Text(checkoutCount == 1
                        ? GoatL10n.sourceText("1 checkout", locale: effectiveLocale)
                        : GoatL10n.sourceText("\(checkoutCount) checkouts", locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 4)
            .listRowBackground(palette.groupedCard.color)
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:350-373.
    private func projectSection(displayName: String) -> some View {
        Section(GoatL10n.sourceText("Project", locale: effectiveLocale)) {
            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Name", locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                HStack(spacing: 12) {
                    TextField(GoatL10n.sourceText("Project name", locale: effectiveLocale), text: Binding(
                        get: { model.draftName ?? displayName },
                        set: { model.draftName = $0 }
                    ))
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityLabel(GoatL10n.sourceText("Project name", locale: effectiveLocale))
                    .submitLabel(.done)
                    .disabled(model.isSavingName)
                    .onSubmit {
                        Task { await model.saveName() }
                    }
                    if model.canSaveName {
                        GoatSecondaryButton(GoatL10n.sourceText("Save", locale: effectiveLocale)) {
                            Task { await model.saveName() }
                        }
                        .accessibilityHint(GoatL10n.sourceText("Save project name", locale: effectiveLocale))
                    }
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .listRowBackground(palette.groupedCard.color)

            if model.editableMembers.contains(where: { model.editing.record(for: $0) != nil }) {
                Button { editSheet = .icon } label: {
                    HStack(spacing: 12) {
                        Text(SettingsProjectEditL10n.projectIcon).foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        SettingsProjectIconTile(icon: projectIcon, title: displayName, side: 28)
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private var projectIcon: SettingsProjectIcon? {
        model.editableMembers.lazy.compactMap { model.editing.record(for: $0)?.icon }.first
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:375-401.
    private func organizeSection(group: SettingsProjectOverviewGroup) -> some View {
        let disabled = model.isOrganizing || model.isOrganizeOffline
        return Section(GoatL10n.sourceText("Organize", locale: effectiveLocale)) {
            SettingsSymbolToggle(
                symbol: "pin",
                label: GoatL10n.sourceText("Pin", locale: effectiveLocale),
                subtitle: projectPinSubtitle(offline: model.isOrganizeOffline),
                isOn: Binding(
                    get: { group.pinned },
                    set: { pinned in Task { await model.setPinned(pinned) } }
                )
            )
            .disabled(disabled)

            Button {
                let nextArchived = !group.archived
                Task { await model.setArchived(nextArchived) }
            } label: {
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Image(systemName: "archivebox")
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(projectArchiveLabel(isArchived: group.archived))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(projectArchiveDescription(isArchived: group.archived))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(disabled)
            .listRowBackground(palette.groupedCard.color)
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:403-440. Reuses ProjectCheckoutRow from CloudAndProjects.
    private func checkoutsSection(members: [SettingsProjectOverviewMember]) -> some View {
        Section(GoatL10n.sourceText("Checkouts", locale: effectiveLocale)) {
            ForEach(members) { member in
                let env = model.environment(for: member.environmentID)
                ProjectCheckoutRow(
                    environmentLabel: env?.label ?? GoatL10n.sourceText("Environment", locale: effectiveLocale),
                    displayURL: env?.displayURL,
                    workspaceRoot: member.workspaceRoot,
                    showsRemove: members.count > 1 || model.hasOtherMembers,
                    removeDisabled: model.isRemoving || !model.canOperate(environmentID: member.environmentID)
                ) {
                    model.requestCheckoutRemoval(member)
                }
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:457-484.
    private func dangerSection(checkoutCount: Int) -> some View {
        Section(GoatL10n.sourceText("Danger", locale: effectiveLocale)) {
            Button {
                model.requestRemovalForSelectedMembers()
            } label: {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: "trash")
                        .font(.body)
                        .foregroundStyle(palette.danger.color)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(projectDangerRowLabel(hasOtherMembers: model.hasOtherMembers, checkoutCount: checkoutCount))
                            .font(.body)
                            .foregroundStyle(palette.danger.color)
                        Text(projectDangerRowDescription(hasOtherMembers: model.hasOtherMembers, checkoutCount: checkoutCount))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer(minLength: 8)
                    if model.isRemoving {
                        ProgressView()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!model.canRemoveSelectedMembers || model.isRemoving)
            .listRowBackground(palette.groupedCard.color)
        }
    }

    // MARK: - Alerts & Confirmation

    private var alertTitle: String {
        model.removalConfirmation?.title ?? model.alert?.title ?? ""
    }

    private var alertMessage: String {
        model.removalConfirmation?.message ?? model.alert?.message ?? ""
    }

    private var alertPresented: Binding<Bool> {
        Binding(
            get: { model.removalConfirmation != nil || model.alert != nil },
            set: { presented in
                guard !presented, !confirmRemovalInFlight else { return }
                if model.removalConfirmation != nil {
                    model.cancelRemoval()
                } else {
                    model.dismissAlert()
                }
            }
        )
    }

    @ViewBuilder
    private var alertActions: some View {
        if let confirmation = model.removalConfirmation {
            Button(confirmation.confirmText, role: .destructive) {
                confirmRemovalInFlight = true
                Task {
                    await model.confirmRemoval()
                    confirmRemovalInFlight = false
                }
            }
            Button(GoatL10n.sourceText("Cancel", locale: effectiveLocale), role: .cancel) {
                model.cancelRemoval()
            }
        } else {
            Button(GoatL10n.sourceText("OK", locale: effectiveLocale), role: .cancel) {
                model.dismissAlert()
            }
        }
    }
}
