import SwiftUI

/// Writable Server Controls sections for `.newThreads`, `.sourceControl`, and `.maintenance`
/// (RN `SettingsServerControlsRouteScreen.tsx`). Agent Behavior sections live in
/// `SettingsServerControlsAgentSections.swift` to stay cleanly under the 800-line ratchet.
struct SettingsServerControlsNewThreadsSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsServerControlsModel

    var body: some View {
        Section {
            if !model.projectSelected {
                choiceRow(
                    label: "Inherit",
                    detail: "Use the repository's goat.json, or Local.",
                    selected: !model.isThreadEnvModeMixed && model.uniformThreadEnvMode == nil,
                    disabled: model.isWriteDisabled
                ) { Task { await model.setDefaultThreadEnvMode(nil) } }
            }
            ForEach(ServerThreadEnvMode.allCases) { mode in
                choiceRow(
                    label: mode.label,
                    detail: mode.detail,
                    selected: !model.isThreadEnvModeMixed && model.uniformThreadEnvMode == mode,
                    disabled: model.isWriteDisabled
                ) { Task { await model.setDefaultThreadEnvMode(mode) } }
            }
        } header: {
            header("Default workspace", mixed: model.isThreadEnvModeMixed)
        }

        Section {
            if !model.projectSelected {
                choiceRow(
                    label: "Inherit",
                    detail: "Use the repository's goat.json, or initialize recursively.",
                    selected: !model.isWorktreeSubmodulesMixed && model.uniformWorktreeSubmodules == nil,
                    disabled: model.isWriteDisabled
                ) { Task { await model.setWorktreeSubmodules(nil) } }
            }
            ForEach(ServerWorktreeSubmodules.allCases) { mode in
                choiceRow(
                    label: mode.label,
                    detail: mode.detail,
                    selected: !model.isWorktreeSubmodulesMixed && model.uniformWorktreeSubmodules == mode,
                    disabled: model.isWriteDisabled
                ) { Task { await model.setWorktreeSubmodules(mode) } }
            }
        } header: {
            header("Worktree submodules", mixed: model.isWorktreeSubmodulesMixed)
        }

        Section {
            ForEach(ServerRuntimeMode.allCases) { mode in
                choiceRow(
                    label: mode.label,
                    detail: mode.detail,
                    selected: model.uniformRuntimeMode == mode,
                    disabled: model.isWriteDisabled
                ) { Task { await model.setDefaultRuntimeMode(mode) } }
            }
        } header: {
            header("Default permissions", mixed: model.uniformRuntimeMode == nil)
        }

        Section {
            ForEach(ServerCodexTurnSurvival.allCases) { mode in
                choiceRow(
                    label: mode.label,
                    detail: "Keep the current Codex turn running on macOS or Linux.",
                    selected: model.uniformCodexTurnSurvival == mode,
                    disabled: model.isWriteDisabled || !model.supportsCodexSurvival
                ) { Task { await model.setCodexTurnSurvival(mode) } }
            }
        } header: {
            header("Keep Codex turns running", mixed: model.uniformCodexTurnSurvival == nil)
        }

        Section {
            ForEach(ServerCodexIsolation.allCases) { mode in
                choiceRow(
                    label: mode.label,
                    detail: model.projectSelected
                        ? "Environment-wide setting. Select All projects to change it."
                        : "Applies to new Codex threads. Existing threads keep their process.",
                    selected: model.uniformCodexIsolation == mode,
                    disabled: model.isWriteDisabled || model.projectSelected || !model.supportsCodexIsolation
                ) { Task { await model.setCodexIsolation(mode) } }
            }
        } header: {
            header("Codex app-servers", mixed: model.uniformCodexIsolation == nil)
        }
    }

    private func header(_ text: String, mixed: Bool) -> some View {
        HStack {
            Text(text)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .textCase(nil)
            Spacer()
            if mixed && !model.isSaving {
                Text("Mixed")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
            }
        }
    }

    private func choiceRow(
        label: String,
        detail: String,
        selected: Bool,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        SettingsMarkedChoiceRow(
            choice: SettingsMarkedChoice(id: label, label: label, detail: detail, isSelected: selected),
            action: action
        )
        .disabled(disabled)
        .opacity(disabled ? 0.5 : 1.0)
    }
}

struct SettingsServerControlsSourceControlSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsServerControlsModel
    @State private var prefixDraft = ""
    @State private var instructionsDraft = ""

    var body: some View {
        Section {
            ForEach(ServerBranchNamingMode.allCases) { mode in
                SettingsMarkedChoiceRow(
                    choice: SettingsMarkedChoice(
                        id: mode.rawValue,
                        label: mode.label,
                        detail: mode.detail,
                        isSelected: model.uniformBranchNamingMode == mode
                    )
                ) {
                    Task { await model.setBranchNamingMode(mode) }
                }
                .disabled(model.isWriteDisabled)
            }

            if model.uniformBranchNamingMode == .staticPrefix {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Use goat or goat/ for goat/add-search. Leave empty for no prefix.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    HStack(spacing: 8) {
                        TextField("No prefix", text: $prefixDraft)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                            .accessibilityLabel("Branch prefix")
                            .padding(.horizontal, 10)
                            .frame(minHeight: 40)
                            .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        Button("Save") {
                            Task { await model.setBranchNamePrefix(prefixDraft) }
                        }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isWriteDisabled)
                    }
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }

            if model.uniformBranchNamingMode == .custom {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Append instructions to the naming prompt.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextField("Use feature/ followed by the issue ID and a short description.", text: $instructionsDraft, axis: .vertical)
                        .lineLimit(3...6)
                        .accessibilityLabel("Branch naming instructions")
                        .padding(10)
                        .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                    Button("Save instructions") {
                        Task { await model.setBranchNameInstructions(instructionsDraft) }
                    }
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.settingsRowAction)
                    .disabled(model.isWriteDisabled)
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }
        } header: {
            sectionHeader("Worktree branch naming")
        }
        .onAppear {
            prefixDraft = model.uniformBranchNamePrefix ?? ""
            instructionsDraft = model.uniformBranchNameInstructions ?? ""
        }
        .onChange(of: model.uniformBranchNamePrefix) { _, next in
            if let next { prefixDraft = next }
        }
        .onChange(of: model.uniformBranchNameInstructions) { _, next in
            if let next { instructionsDraft = next }
        }

        Section {
            SettingsSymbolToggle(
                symbol: "arrow.triangle.merge",
                label: "Remove agent credits when merging",
                subtitle: "Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors.",
                isOn: Binding(
                    get: { model.uniformRemoveAgentCreditsOnMerge ?? false },
                    set: { value in Task { await model.setRemoveAgentCreditsOnMerge(value) } }
                )
            )
            .disabled(model.isWriteDisabled)
        } header: {
            sectionHeader("Pull requests")
        }

        if !model.projectSelected {
            Section {
                ForEach(["github": "GitHub", "gitlab": "GitLab"].sorted(by: { $0.key < $1.key }), id: \.key) { kind, label in
                    SettingsSymbolToggle(
                        symbol: nil,
                        label: label,
                        isOn: Binding(
                            get: { model.isSourceControlProviderOffered(kind) ?? false },
                            set: { value in Task { await model.setOfferedSourceControlProvider(kind, offered: value) } }
                        )
                    )
                    .disabled(model.isWriteDisabled || !model.supportsOfferedHosts)
                }
            } header: {
                sectionHeader("Project sources")
            } footer: {
                Text("Hosts offered when adding or publishing a project.")
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }

        Section {
            SettingsSymbolToggle(
                symbol: "arrow.down.circle",
                label: "Automatically pull",
                subtitle: "Keep the default branch current when there are no local changes.",
                isOn: Binding(
                    get: { model.uniformDefaultAutoPull ?? false },
                    set: { value in Task { await model.setDefaultAutoPull(value) } }
                )
            )
            .disabled(model.isWriteDisabled)
        } header: {
            sectionHeader("Default branch")
        }

        Section {
            SettingsSymbolToggle(
                symbol: "folder",
                label: "Clone into host folders",
                subtitle: "Clones go to github.com/owner/repo under the Add project folder, like ghq.",
                isOn: Binding(
                    get: { model.uniformGhqCloneLayout ?? false },
                    set: { value in Task { await model.setGhqCloneLayout(value) } }
                )
            )
            .disabled(model.isWriteDisabled)
        } header: {
            sectionHeader("Clones")
        }

        Section {
            SettingsSymbolToggle(
                symbol: "arrow.triangle.branch",
                label: "Start from remote",
                subtitle: "Uses the latest commit of the base branch's tracked remote branch, or the same-named branch on origin.",
                isOn: Binding(
                    get: { model.uniformNewWorktreesStartFromOrigin ?? true },
                    set: { value in Task { await model.setNewWorktreesStartFromOrigin(value) } }
                )
            )
            .disabled(model.isWriteDisabled)
        } header: {
            sectionHeader("Worktrees")
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}

struct SettingsServerControlsMaintenanceSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsServerControlsModel
    let canOpenDetail: Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void

    var body: some View {
        if !model.projectSelected && !model.targets.isEmpty {
            Section {
                ForEach(model.targets) { target in
                    if canOpenDetail {
                        Button {
                            onOpen(SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": target.environmentID]))
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "server.rack")
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                Text(target.label)
                                    .font(.body)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Text("Server and provider updates")
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Image(systemName: "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(palette.iconMuted.color)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(palette.card.color)
                    }
                }
            } header: {
                sectionHeader("Manage environments")
            }
        }

        Section {
            SettingsSymbolToggle(
                symbol: "bolt.circle",
                label: "Keep awake while agents work",
                subtitle: model.supportsKeepAwake
                    ? "Prevent idle sleep during active runs on the selected servers. Closing a laptop lid can still put it to sleep."
                    : "One or more selected servers does not support this setting.",
                isOn: Binding(
                    get: { model.uniformKeepAwakeWhileAgentsWork ?? true },
                    set: { value in Task { await model.setKeepAwakeWhileAgentsWork(value) } }
                )
            )
            .disabled(model.isWriteDisabled || !model.supportsKeepAwake)
        } header: {
            sectionHeader("Power")
        }

        Section {
            SettingsSymbolToggle(
                symbol: "arrow.clockwise",
                label: "Check provider updates",
                subtitle: model.projectSelected
                    ? "Environment-wide setting. Select All projects to change it."
                    : "Check installed provider CLIs for newer versions and fetch model catalog updates.",
                isOn: Binding(
                    get: { model.uniformEnableProviderUpdateChecks ?? true },
                    set: { value in Task { await model.setEnableProviderUpdateChecks(value) } }
                )
            )
            .disabled(model.isWriteDisabled || model.projectSelected)

            SettingsSymbolToggle(
                symbol: "arrow.down.circle",
                label: "Automatic server updates",
                subtitle: model.projectSelected
                    ? "Environment-wide setting. Select All projects to change it."
                    : model.supportsAutomaticServerUpdates
                        ? "When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back."
                        : "Update this server to change this setting.",
                isOn: Binding(
                    get: { model.uniformAutomaticServerUpdates ?? true },
                    set: { value in Task { await model.setAutomaticServerUpdates(value) } }
                )
            )
            .disabled(model.isWriteDisabled || model.projectSelected || !model.supportsAutomaticServerUpdates)

            SettingsSymbolToggle(
                symbol: "arrow.uturn.forward",
                label: "Continue after restart",
                subtitle: model.supportsContinuation
                    ? "Resume interrupted threads after an update or restart."
                    : "Update older servers to control restart continuation.",
                isOn: Binding(
                    get: { model.uniformContinueThreadsAfterServerUpdate ?? true },
                    set: { value in Task { await model.setContinueThreadsAfterServerUpdate(value) } }
                )
            )
            .disabled(model.isWriteDisabled || !model.supportsContinuation)

            Button {
                Task { await model.checkFleetUpdates() }
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Check for updates now")
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        if let result = model.fleetUpdateResult {
                            Text("Server updates: \(result.serverUpdateCount) · Runtime updates: \(result.runtimeUpdateCount)")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    Spacer()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.isSaving)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader("Updates")
        }

        Section {
            SettingsSymbolToggle(
                symbol: "chart.bar.xaxis",
                label: "Share usage data",
                subtitle: model.supportsTelemetryConsent
                    ? "Send GOAT which providers, models and features you use, turn results, durations and token counts. Never prompts, responses, code or credentials."
                    : "Update the selected servers to change this setting.",
                isOn: Binding(
                    get: { model.uniformTelemetryConsent == .granted },
                    set: { value in Task { await model.setTelemetryConsent(value ? .granted : .declined) } }
                )
            )
            .disabled(model.isWriteDisabled || model.projectSelected || !model.supportsTelemetryConsent)
        } header: {
            sectionHeader("Privacy")
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}
