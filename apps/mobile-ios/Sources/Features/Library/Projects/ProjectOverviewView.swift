import SwiftUI

// RN entry: apps/mobile/src/Stack.tsx:405 SettingsProjectOverview.
// SettingsProjectOverviewRouteScreen.tsx:54 and ProjectOverviewContent :138.

public struct ProjectOverviewView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var groupID: String?
    public var threads: [ProjectRemovalThread]
    public var unloadedThreadCount: ProjectUnloadedThreadCount
    /// nil until edited; the field shows `draftName ?? displayName` (RN SettingsProjectOverviewRouteScreen.tsx:160, :222).
    @State private var draftName: String?
    @State private var saving = false
    @State private var confirmRemovalInFlight = false

    public init(
        viewModel: ProjectsManagerViewModel,
        groupID: String?,
        threads: [ProjectRemovalThread] = [],
        // P15C-08: without real counts the removal confirm says "delete its threads?" (RN null count), never "none".
        unloadedThreadCount: ProjectUnloadedThreadCount = .unknown
    ) {
        self.viewModel = viewModel
        self.groupID = groupID
        self.threads = threads
        self.unloadedThreadCount = unloadedThreadCount
    }

    private var group: ManagedProjectGroup? {
        guard let groupID else { return nil }
        return viewModel.projects.first { $0.id == groupID }
    }

    public var body: some View {
        NavigationStack {
            Form {
                if let group {
                    overview(group)
                } else if groupID != nil {
                    missingCheckout
                } else {
                    chooseProject
                }
            }
            .addProjectScreen(locale.sourceText("Project overview"), palette: palette)
            .alert(alertTitle, isPresented: alertPresented) {
                alertActions
            } message: {
                Text(alertMessage)
            }
            .task {
                if viewModel.projects.isEmpty { await viewModel.refresh() }
            }
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:107-116.
    private var chooseProject: some View {
        Section {
            Text(locale.sourceText("Choose a project with the filter above to manage its name, checkouts and removal."))
                .font(.body)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private var missingCheckout: some View {
        Section {
            Text(locale.sourceText("This project has no checkout on the selected connected environments. Change the filter above."))
                .font(.body)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    @ViewBuilder
    private func overview(_ group: ManagedProjectGroup) -> some View {
        header(group)
        projectSection(group)
        if group.canOrganize { organizeSection(group) }
        checkoutSection(group)
        dangerSection(group)
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:326-344.
    private func header(_ group: ManagedProjectGroup) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 2) {
                Text(group.displayName)
                    .font(.title3)
                    .foregroundStyle(palette.foreground.color)
                Text(group.members.count == 1 ? locale.sourceText("1 checkout") : locale.sourceText("\(group.members.count) checkouts"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:347-370.
    private func projectSection(_ group: ManagedProjectGroup) -> some View {
        let trimmed = (draftName ?? group.displayName).trimmingCharacters(in: .whitespacesAndNewlines)
        let canSave = !saving && !trimmed.isEmpty && trimmed != group.displayName
        return Section(locale.sourceText("Project")) {
            Text(locale.sourceText("Name"))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            HStack(spacing: 12) {
                TextField(locale.sourceText("Project name"), text: nameBinding(group))
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityLabel(locale.sourceText("Project name"))
                    .submitLabel(.done)
                    .disabled(saving)
                    .onSubmit { save(group) }
                if canSave {
                    GoatSecondaryButton(locale.sourceText("Save")) { save(group) }
                        .accessibilityHint(locale.sourceText("Save project name"))
                }
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:373-397.
    private func organizeSection(_ group: ManagedProjectGroup) -> some View {
        let locked = group.isOrganizeOffline || !group.canOperate
        return Section(locale.sourceText("Organize")) {
            Toggle(isOn: pinBinding(group)) {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(locale.sourceText("Pin")).font(.body)
                        Text(projectPinSubtitle(offline: group.isOrganizeOffline))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                } icon: {
                    Image(systemName: "pin").foregroundStyle(palette.icon.color)
                }
            }
            .disabled(locked)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            Button {
                let archived = !group.isArchived
                let id = group.id
                Task { await viewModel.setArchived(groupID: id, archived: archived) }
            } label: {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(projectArchiveLabel(isArchived: group.isArchived))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(projectArchiveDescription(isArchived: group.isArchived))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                } icon: {
                    Image(systemName: "archivebox").foregroundStyle(palette.icon.color)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(locked)
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:400-437.
    private func checkoutSection(_ group: ManagedProjectGroup) -> some View {
        Section(locale.sourceText("Checkouts")) {
            ForEach(group.members) { member in
                ProjectCheckoutRow(
                    environmentLabel: member.environmentLabel ?? locale.sourceText("Environment"),
                    displayURL: viewModel.environments.first(where: { $0.id == member.environmentId })?.displayURL,
                    workspaceRoot: member.workspaceRoot,
                    showsRemove: group.members.count > 1 || group.hasOtherMembers,
                    removeDisabled: !group.canOperate || viewModel.removalPending
                ) {
                    viewModel.requestCheckoutRemoval(groupID: group.id, member: member, threads: threads, unloadedThreadCount: unloadedThreadCount)
                }
            }
        }
    }

    // RN: SettingsProjectOverviewRouteScreen.tsx:454-481 and confirm :258-264.
    private func dangerSection(_ group: ManagedProjectGroup) -> some View {
        let count = group.members.count
        return Section(locale.sourceText("Danger")) {
            Button {
                viewModel.requestRemoval(
                    groupID: group.id,
                    threads: threads,
                    unloadedThreadCount: unloadedThreadCount
                )
            } label: {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(projectDangerRowLabel(hasOtherMembers: group.hasOtherMembers, checkoutCount: count))
                            .font(.body)
                            .foregroundStyle(palette.danger.color)
                        Text(projectDangerRowDescription(hasOtherMembers: group.hasOtherMembers, checkoutCount: count))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                } icon: {
                    Image(systemName: "trash").foregroundStyle(palette.danger.color)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(!group.canOperate || viewModel.removalPending)
        }
    }

    private func pinBinding(_ group: ManagedProjectGroup) -> Binding<Bool> {
        Binding(
            get: { viewModel.projects.first { $0.id == group.id }?.isPinned ?? group.isPinned },
            set: { pinned in
                let id = group.id
                Task { await viewModel.setPinned(groupID: id, pinned: pinned) }
            }
        )
    }

    private func save(_ group: ManagedProjectGroup) {
        let trimmed = (draftName ?? group.displayName).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !saving, !trimmed.isEmpty, trimmed != group.displayName else { return }
        saving = true
        let id = group.id
        Task {
            await viewModel.rename(groupID: id, title: trimmed)
            saving = false
        }
    }

    private func nameBinding(_ group: ManagedProjectGroup) -> Binding<String> {
        Binding(
            get: { draftName ?? group.displayName },
            set: { draftName = $0 }
        )
    }

    private var removal: ProjectRemovalConfirmation? {
        guard let confirmation = viewModel.removalConfirmation, confirmation.groupID == groupID else { return nil }
        return confirmation
    }

    private var alertTitle: String { removal?.title ?? viewModel.alert?.title ?? "" }
    private var alertMessage: String { removal?.message ?? viewModel.alert?.message ?? "" }

    private var alertPresented: Binding<Bool> {
        Binding(
            get: { removal != nil || (viewModel.alert != nil && viewModel.removalConfirmation == nil) },
            set: { presented in
                guard !presented, !confirmRemovalInFlight else { return }
                if viewModel.removalConfirmation != nil {
                    viewModel.cancelRemoval()
                } else {
                    viewModel.dismissAlert()
                }
            }
        )
    }

    @ViewBuilder
    private var alertActions: some View {
        if let removal {
            Button(removal.confirmButton, role: .destructive) {
                confirmRemovalInFlight = true
                Task {
                    await viewModel.confirmRemoval()
                    confirmRemovalInFlight = false
                }
            }
            Button(locale.sourceText("Cancel"), role: .cancel) { viewModel.cancelRemoval() }
        } else {
            Button(locale.sourceText("OK"), role: .cancel) { viewModel.dismissAlert() }
        }
    }
}

// RN: SettingsServerControlsRouteScreen.tsx:109 mounts the new-threads page.
// Choices: :134-144. Rows: :371-410. Stack title: Stack.tsx:315-318.
public struct ProjectDefaultWorkspaceSection: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var groupID: String

    public init(viewModel: ProjectsManagerViewModel, groupID: String) {
        self.viewModel = viewModel
        self.groupID = groupID
    }

    private var group: ManagedProjectGroup? {
        viewModel.projects.first { $0.id == groupID }
    }

    public var body: some View {
        if let group {
            choiceSection(
                title: locale.sourceText("Default workspace"),
                choices: availableProjectThreadEnvModes(projectSelected: true),
                selected: group.threadEnvMode,
                enabled: group.canOperate
            ) { mode in
                let id = group.id
                Task { await viewModel.setThreadEnvMode(groupID: id, mode: mode) }
            }
            choiceSection(
                title: locale.sourceText("Worktree submodules"),
                choices: availableProjectWorktreeSubmoduleModes(projectSelected: true),
                selected: group.submoduleMode,
                enabled: group.canOperate
            ) { mode in
                let id = group.id
                Task { await viewModel.setSubmoduleMode(groupID: id, mode: mode) }
            }
        } else {
            Text(locale.sourceText("Select a project with a checkout on a connected environment."))
                .font(.body)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private func choiceSection<Choice: Identifiable>(
        title: String,
        choices: [Choice],
        selected: Choice.ID,
        enabled: Bool,
        onSelect: @escaping (Choice.ID) -> Void
    ) -> some View where Choice.ID: Hashable {
        Section(title) {
            ForEach(choices) { choice in
                let isSelected = choice.id == selected
                Button {
                    onSelect(choice.id)
                } label: {
                    HStack(alignment: .center, spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(choiceLabel(choice))
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            Text(choiceDetail(choice))
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if isSelected {
                            Image(systemName: "checkmark")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!enabled)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
    }

    private func choiceLabel<Choice>(_ choice: Choice) -> String {
        if let choice = choice as? ProjectThreadEnvChoice { return choice.label }
        if let choice = choice as? ProjectSubmoduleChoice { return choice.label }
        return ""
    }

    private func choiceDetail<Choice>(_ choice: Choice) -> String {
        if let choice = choice as? ProjectThreadEnvChoice { return choice.detail }
        if let choice = choice as? ProjectSubmoduleChoice { return choice.detail }
        return ""
    }
}

/// One checkout of a managed project (RN SettingsProjectOverviewRouteScreen.tsx:400-437).
struct ProjectCheckoutRow: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    let environmentLabel: String
    let displayURL: String?
    let workspaceRoot: String
    let showsRemove: Bool
    let removeDisabled: Bool
    let remove: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(environmentLabel)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
            if let displayURL, !displayURL.isEmpty {
                Text(displayURL)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(workspaceRoot)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .textSelection(.enabled)
            if showsRemove {
                Button(locale.sourceText("Remove checkout"), role: .destructive, action: remove)
                    .disabled(removeDisabled)
                    .accessibilityLabel(locale.sourceText("Remove checkout \(workspaceRoot)"))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        // A tap on the checkout text must not remove it (pass-12 P12O1-03; RN runs only the pressed control).
        .buttonStyle(.settingsRowAction)
    }
}
