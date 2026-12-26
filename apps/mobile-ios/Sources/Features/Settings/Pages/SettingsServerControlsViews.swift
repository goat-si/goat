import SwiftUI

/// Writable Server Controls sections for `.newThreads`, `.sourceControl`, and `.maintenance`
/// (RN `SettingsServerControlsRouteScreen.tsx`). Agent Behavior sections live in
/// `SettingsServerControlsAgentSections.swift` to stay cleanly under the 800-line ratchet.
struct SettingsServerControlsNewThreadsSections: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsServerControlsModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        Section {
            if !model.projectSelected {
                choiceRow(
                    label: GoatL10n.sourceText("Inherit", locale: effectiveLocale),
                    detail: GoatL10n.sourceText("Use the repository's goat.json, or Local.", locale: effectiveLocale),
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
                    label: GoatL10n.sourceText("Inherit", locale: effectiveLocale),
                    detail: GoatL10n.sourceText("Use the repository's goat.json, or initialize recursively.", locale: effectiveLocale),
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
                    detail: GoatL10n.sourceText("Keep the current Codex turn running on macOS or Linux.", locale: effectiveLocale),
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
                        ? GoatL10n.sourceText("Environment-wide setting. Select All projects to change it.", locale: effectiveLocale)
                        : GoatL10n.sourceText("Applies to new Codex threads. Existing threads keep their process.", locale: effectiveLocale),
                    selected: model.uniformCodexIsolation == mode,
                    disabled: model.isWriteDisabled || model.projectSelected || !model.supportsCodexIsolation
                ) { Task { await model.setCodexIsolation(mode) } }
            }
        } header: {
            header("Codex app-servers", mixed: model.uniformCodexIsolation == nil)
        }
    }

    private func header(_ text: GoatL10nSourceText, mixed: Bool) -> some View {
        HStack {
            Text(GoatL10n.sourceText(text, locale: effectiveLocale))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .textCase(nil)
            Spacer()
            if mixed && !model.isSaving {
                Text(GoatL10n.sourceText("Mixed", locale: effectiveLocale))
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
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsServerControlsModel
    @State private var prefixDraft = ""
    @State private var instructionsDraft = ""

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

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
                    Text(GoatL10n.sourceText("Use goat or goat/ for goat/add-search. Leave empty for no prefix.", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    HStack(spacing: 8) {
                        TextField(GoatL10n.sourceText("No prefix", locale: effectiveLocale), text: $prefixDraft)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                            .accessibilityLabel(GoatL10n.sourceText("Branch prefix", locale: effectiveLocale))
                            .padding(.horizontal, 10)
                            .frame(minHeight: 40)
                            .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        Button(GoatL10n.sourceText("Save", locale: effectiveLocale)) {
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
                    Text(GoatL10n.sourceText("Append instructions to the naming prompt.", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextField(GoatL10n.sourceText("Use feature/ followed by the issue ID and a short description.", locale: effectiveLocale), text: $instructionsDraft, axis: .vertical)
                        .lineLimit(3...6)
                        .accessibilityLabel(GoatL10n.sourceText("Branch naming instructions", locale: effectiveLocale))
                        .padding(10)
                        .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                    Button(GoatL10n.sourceText("Save instructions", locale: effectiveLocale)) {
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
                label: GoatL10n.sourceText("Remove agent credits when merging", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors.", locale: effectiveLocale),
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
                Text(GoatL10n.sourceText("Hosts offered when adding or publishing a project.", locale: effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }

        Section {
            SettingsSymbolToggle(
                symbol: "arrow.down.circle",
                label: GoatL10n.sourceText("Automatically pull", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Keep the default branch current when there are no local changes.", locale: effectiveLocale),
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
                label: GoatL10n.sourceText("Clone into host folders", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Clones go to github.com/owner/repo under the Add project folder, like ghq.", locale: effectiveLocale),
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
                label: GoatL10n.sourceText("Start from remote", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Uses the latest commit of the base branch's tracked remote branch, or the same-named branch on origin.", locale: effectiveLocale),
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

    private func sectionHeader(_ text: GoatL10nSourceText) -> some View {
        Text(GoatL10n.sourceText(text, locale: effectiveLocale))
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}

struct SettingsServerControlsMaintenanceSections: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsServerControlsModel
    let canOpenDetail: Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if !model.projectSelected && canOpenDetail && !model.targets.isEmpty {
            Section {
                ForEach(model.targets) { target in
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
                            Text(GoatL10n.sourceText("Server and provider updates", locale: effectiveLocale))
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
            } header: {
                sectionHeader("Manage environments")
            }
        }

        Section {
            SettingsSymbolToggle(
                symbol: "bolt.circle",
                label: GoatL10n.sourceText("Keep awake while agents work", locale: effectiveLocale),
                subtitle: model.supportsKeepAwake
                    ? GoatL10n.sourceText("Prevent idle sleep during active runs on the selected servers. Closing a laptop lid can still put it to sleep.", locale: effectiveLocale)
                    : GoatL10n.sourceText("One or more selected servers does not support this setting.", locale: effectiveLocale),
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
                label: GoatL10n.sourceText("Check provider updates", locale: effectiveLocale),
                subtitle: model.projectSelected
                    ? GoatL10n.sourceText("Environment-wide setting. Select All projects to change it.", locale: effectiveLocale)
                    : GoatL10n.sourceText("Check installed provider CLIs for newer versions and fetch model catalog updates.", locale: effectiveLocale),
                isOn: Binding(
                    get: { model.uniformEnableProviderUpdateChecks ?? true },
                    set: { value in Task { await model.setEnableProviderUpdateChecks(value) } }
                )
            )
            .disabled(model.isWriteDisabled || model.projectSelected)

            SettingsSymbolToggle(
                symbol: "arrow.down.circle",
                label: GoatL10n.sourceText("Automatic server updates", locale: effectiveLocale),
                subtitle: model.projectSelected
                    ? GoatL10n.sourceText("Environment-wide setting. Select All projects to change it.", locale: effectiveLocale)
                    : model.supportsAutomaticServerUpdates
                        ? GoatL10n.sourceText("When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back.", locale: effectiveLocale)
                        : GoatL10n.sourceText("Update this server to change this setting.", locale: effectiveLocale),
                isOn: Binding(
                    get: { model.uniformAutomaticServerUpdates ?? true },
                    set: { value in Task { await model.setAutomaticServerUpdates(value) } }
                )
            )
            .disabled(model.isWriteDisabled || model.projectSelected || !model.supportsAutomaticServerUpdates)

            SettingsSymbolToggle(
                symbol: "arrow.uturn.forward",
                label: GoatL10n.sourceText("Continue after restart", locale: effectiveLocale),
                subtitle: model.supportsContinuation
                    ? GoatL10n.sourceText("Resume interrupted threads after an update or restart.", locale: effectiveLocale)
                    : GoatL10n.sourceText("Update older servers to control restart continuation.", locale: effectiveLocale),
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
                        Text(GoatL10n.sourceText("Check for updates now", locale: effectiveLocale))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        if let result = model.fleetUpdateResult {
                            Text(GoatL10n.sourceText("Server updates: \(result.serverUpdateCount) · Runtime updates: \(result.runtimeUpdateCount)", locale: effectiveLocale))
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
                label: GoatL10n.sourceText("Share usage data", locale: effectiveLocale),
                subtitle: model.supportsTelemetryConsent
                    ? GoatL10n.sourceText("Send GOAT which providers, models and features you use, turn results, durations and token counts. Never prompts, responses, code or credentials.", locale: effectiveLocale)
                    : GoatL10n.sourceText("Update the selected servers to change this setting.", locale: effectiveLocale),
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

    private func sectionHeader(_ text: GoatL10nSourceText) -> some View {
        Text(GoatL10n.sourceText(text, locale: effectiveLocale))
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}
