import SwiftUI

// RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:686-958 (AddProjectNewScreen).
struct AddProjectNewPage: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: ProjectsManagerViewModel
    var onConnectHub: () -> Void = {}
    @State private var name = ""
    @State private var publishes = false
    @State private var publishKind: String?
    @State private var errorText: String?
    @State private var awaitedLoad = false
    /// The accounts each computer can publish with, by computer.
    @State private var loadedTargets: [String: [NewProjectPublishTarget]] = [:]

    private var options: [AddProjectEnvironment] {
        viewModel.environments.filter(\.offersNewProject)
    }

    private var environment: AddProjectEnvironment? {
        options.first { $0.id == viewModel.selectedEnvironmentID }
    }

    private var showMachines: Bool {
        options.count > 1 || (environment == nil && !options.isEmpty)
    }

    private var trimmedName: String {
        name.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var publishTargets: [NewProjectPublishTarget] {
        guard let environment else { return [] }
        return environment.newProjectPublishTargets.isEmpty ? loadedTargets[environment.id] ?? [] : environment.newProjectPublishTargets
    }

    private var publishTarget: NewProjectPublishTarget? {
        selectedNewProjectPublishTarget(publishTargets, selectedID: publishKind)
    }

    private var busy: Bool { viewModel.isCreatingProject }

    var body: some View {
        Form {
            if let errorText {
                Section { ProjectInlineMessage(text: errorText, tone: .danger) }
            }
            if let environment {
                nameSection(environment)
                if showMachines { machineSection }
                if let publishTarget { publishSection(publishTarget, environment: environment) }
                createSection
                existingSection
            } else if !options.isEmpty {
                machineSection
            } else if awaitedLoad || !viewModel.environments.isEmpty {
                Section { AddProjectUnavailableEnvironment(onConnectHub: onConnectHub) }
            }
        }
        .addProjectScreen(localized("New project"), palette: palette)
        .projectFailureAlert(viewModel)
        .task {
            if viewModel.environments.isEmpty { await viewModel.refresh() }
            awaitedLoad = true
        }
        // Asked of the chosen computer only. Without an answer the project can still be made, just not published.
        .task(id: environment?.id) {
            guard let id = environment?.id, let targets = try? await viewModel.client.newProjectPublishTargets(environmentID: id) else { return }
            loadedTargets[id] = targets
        }
    }

    // RN: AddProjectScreen.tsx:836-867
    private func nameSection(_ environment: AddProjectEnvironment) -> some View {
        Section {
            TextField(localized("Project name"), text: $name)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .onSubmit { create(environment) }
            if let preview = newProjectPathPreview(
                environment: environment,
                name: trimmedName,
                showMachines: showMachines
            ) {
                Text(preview)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
            }
        }
    }

    // RN: AddProjectScreen.tsx:722-750
    private var machineSection: some View {
        Section {
            ForEach(options) { option in
                selectionRow(option.label, selected: option.id == environment?.id) {
                    viewModel.selectedEnvironmentID = option.id
                }
            }
        }
    }

    // RN: AddProjectScreen.tsx:868-927. The switch row, then provider rows only while it is on and several are ready.
    private func publishSection(_ target: NewProjectPublishTarget, environment: AddProjectEnvironment) -> some View {
        let title = NewProjectCopy.createPrivateRepository(provider: target.label)
        let subtitle: String? = {
            if !trimmedName.isEmpty, let root = environment.newProjectsRoot {
                return newProjectRepositoryName(owner: target.owner, workspaceRoot: newProjectWorkspacePath(root: root, name: trimmedName))
            }
            return target.owner
        }()
        return Section {
            Toggle(isOn: $publishes) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
            .tint(palette.primary.color)
            .accessibilityLabel(title)
            if publishes && publishTargets.count > 1 {
                ForEach(publishTargets) { candidate in
                    selectionRow(candidate.label, selected: candidate.id == target.id) {
                        publishKind = candidate.id
                    }
                }
            }
        }
    }

    private var createSection: some View {
        Section {
            GoatPrimaryButton(localized("Create project"), isFullWidth: true, isDisabled: busy || trimmedName.isEmpty) {
                if let environment { create(environment) }
            }
            .projectActionRow()
        }
    }

    // RN: AddProjectScreen.tsx:930-943.
    private var existingSection: some View {
        Section {
            Button(action: dismiss.callAsFunction) {
                HStack(spacing: 12) {
                    Image(systemName: "folder.badge.plus")
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(localized("Add existing project"))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(localized("Open a folder or clone a repository"))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
        }
    }

    private func selectionRow(_ title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                if selected {
                    Image(systemName: "checkmark")
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    // RN: AddProjectScreen.tsx:752-826
    private func create(_ environment: AddProjectEnvironment) {
        guard !busy, !trimmedName.isEmpty else { return }
        errorText = nil
        let projectName = trimmedName
        let environmentID = environment.id
        let target = publishes ? publishTarget : nil
        Task {
            switch await viewModel.submitNewProject(environmentID: environmentID, name: projectName, publishTarget: target) {
            case .opened:
                // The draft hand-off goes through viewModel.draftHandoff (RN openNewTaskDraft, :819-826).
                break
            case .notReached:
                name = ""
                errorText = NewProjectCopy.notReachedYet
            case .failed(let message):
                errorText = message
            case .ignored:
                break
            }
        }
    }
}

