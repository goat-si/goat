import SwiftUI

/// Writable Agent Behavior sections: Workspace/Terminal access, Built-in Skills, Final Confirm,
/// Response Streaming, Preview Browser & Blocked Hosts, Computer Use + Read-Only Strict Input Guards
/// (PR #6859 / #6753), GOAT Tools Listing, and Standing Instructions.
struct SettingsServerControlsAgentSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsServerControlsModel
    @State private var blockedHostInput = ""
    @State private var standingInstructionsDraft = ""

    var body: some View {
        workspaceAndTerminalSections
        builtInSkillsSection
        finalConfirmAndStreamingSections
        previewBrowserSection
        computerUseSection
        toolListingAndStandingInstructionsSections
    }

    @ViewBuilder
    private var workspaceAndTerminalSections: some View {
        Section {
            ForEach(ServerWorkspaceAccess.allCases) { access in
                SettingsMarkedChoiceRow(
                    choice: SettingsMarkedChoice(
                        id: access.rawValue,
                        label: access.label,
                        detail: "",
                        isSelected: model.uniformAgentWorkspaceAccess == access
                    )
                ) { Task { await model.setAgentWorkspaceAccess(access) } }
                .disabled(model.isWriteDisabled)
            }
        } header: {
            HStack {
                sectionHeader("Agent workspace access")
                Spacer()
                Button("Reset") {
                    Task { await model.setAgentWorkspaceAccess(.off) }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .textCase(nil)
                .disabled(model.isWriteDisabled)
            }
        } footer: {
            Text("Explicit agent consent is also required. Off blocks new workspace calls.")
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }

        Section {
            ForEach(ServerTerminalAccess.allCases) { access in
                SettingsMarkedChoiceRow(
                    choice: SettingsMarkedChoice(
                        id: access.rawValue,
                        label: access.label,
                        detail: "",
                        isSelected: model.uniformAgentTerminalAccess == access
                    )
                ) { Task { await model.setAgentTerminalAccess(access) } }
                .disabled(model.isWriteDisabled)
            }
        } header: {
            HStack {
                sectionHeader("Agent terminal access")
                Spacer()
                Button("Reset") {
                    Task { await model.setAgentTerminalAccess(.off) }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .textCase(nil)
                .disabled(model.isWriteDisabled)
            }
        } footer: {
            Text("Operate permits shell execution with the server's OS file and network authority. Off blocks new calls but does not stop running terminals.")
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    @ViewBuilder
    private var builtInSkillsSection: some View {
        if !model.supportedBuiltInSkills.isEmpty {
            Section {
                ForEach(model.supportedBuiltInSkills) { skill in
                    let isOn = model.builtInSkillEnabled(skill)
                    if model.projectSelected {
                        DisclosureGroup(
                            isExpanded: Binding(
                                get: { model.expandedBuiltInSkills.contains(skill) },
                                set: { _ in model.toggleBuiltInSkillDisclosure(skill) }
                            )
                        ) {
                            Text(skill.fullDescription)
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.vertical, 4)
                            SettingsMarkedChoiceRow(
                                choice: SettingsMarkedChoice(id: "on", label: "On", detail: "Enable for this project.", isSelected: isOn == true)
                            ) { Task { await model.setBuiltInSkill(skill, enabled: true) } }
                            .disabled(model.isWriteDisabled)
                            SettingsMarkedChoiceRow(
                                choice: SettingsMarkedChoice(id: "off", label: "Off", detail: "Keep it out of the $ menu and turns.", isSelected: isOn == false)
                            ) { Task { await model.setBuiltInSkill(skill, enabled: false) } }
                            .disabled(model.isWriteDisabled)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "hammer")
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(skill.title)
                                        .font(.body)
                                        .foregroundStyle(palette.foreground.color)
                                    Text(skill.compactSubtitle)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer()
                                Text(isOn == nil ? "Mixed" : (isOn == true ? "On" : "Off"))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .listRowBackground(palette.card.color)
                    } else {
                        SettingsSymbolToggle(
                            symbol: "hammer",
                            label: skill.title,
                            subtitle: isOn == nil ? "Mixed · \(skill.compactSubtitle)" : skill.compactSubtitle,
                            isOn: Binding(
                                get: { isOn ?? false },
                                set: { value in Task { await model.setBuiltInSkill(skill, enabled: value) } }
                            )
                        )
                        .disabled(model.isWriteDisabled)
                    }
                }
            } header: {
                sectionHeader("Built-in skills")
            }
        }
    }

    @ViewBuilder
    private var finalConfirmAndStreamingSections: some View {
        Section {
            SettingsSymbolToggle(
                symbol: "checkmark.shield",
                label: "Final confirmation before external actions",
                subtitle: "Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.",
                isOn: Binding(
                    get: { model.uniformFinalConfirm ?? false },
                    set: { value in Task { await model.setFinalConfirm(value) } }
                )
            )
            .disabled(model.isWriteDisabled)
        } header: {
            sectionHeader("Final confirmation")
        }

        Section {
            ForEach(ServerResponseStreamingMode.allCases) { mode in
                SettingsMarkedChoiceRow(
                    choice: SettingsMarkedChoice(
                        id: mode.rawValue,
                        label: mode.label,
                        detail: mode.detail,
                        isSelected: model.uniformResponseStreamingMode == mode
                    )
                ) { Task { await model.setResponseStreamingMode(mode) } }
                .disabled(model.isWriteDisabled)
            }
        } header: {
            sectionHeader("Response streaming")
        }
    }

    @ViewBuilder
    private var previewBrowserSection: some View {
        Section {
            SettingsSymbolToggle(
                symbol: "globe",
                label: "Agent browser access",
                subtitle: "Allow agents to use the in-app preview browser.",
                isOn: Binding(
                    get: { model.uniformEnableAgentBrowserAccess ?? true },
                    set: { value in Task { await model.setEnableAgentBrowserAccess(value) } }
                )
            )
            .disabled(model.isWriteDisabled)

            VStack(alignment: .leading, spacing: 8) {
                Text("Blocked browser hosts")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)

                if !model.supportsBlockedBrowserHosts {
                    Text("This computer does not block browser hosts for agents yet. Turn off Agent browser access to keep agents out of the browser.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    Text("Agents cannot use these hosts or their subdomains. Select one environment to edit its list.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)

                    if let hosts = model.blockedBrowserHosts {
                        ForEach(hosts, id: \.self) { host in
                            HStack {
                                Text(host)
                                    .font(.subheadline.monospaced())
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Button("Remove", role: .destructive) {
                                    Task { await model.removeBlockedBrowserHost(host) }
                                }
                                .font(.footnote.weight(.medium))
                                .buttonStyle(.settingsRowAction)
                                .disabled(model.isWriteDisabled || model.projectSelected)
                                .accessibilityLabel("Remove \(host)")
                            }
                        }

                        HStack(spacing: 8) {
                            TextField("example.com", text: $blockedHostInput)
                                .autocorrectionDisabled()
                                #if os(iOS)
                                .textInputAutocapitalization(.never)
                                .keyboardType(.URL)
                                #endif
                                .accessibilityLabel("Host to block")
                                .padding(.horizontal, 10)
                                .frame(minHeight: 40)
                                .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                                )
                                .disabled(model.isWriteDisabled || model.projectSelected)
                            Button("Add host") {
                                let candidate = blockedHostInput
                                Task {
                                    if await model.addBlockedBrowserHost(candidate) {
                                        blockedHostInput = ""
                                    }
                                }
                            }
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .buttonStyle(.settingsRowAction)
                            .disabled(model.isWriteDisabled || model.projectSelected)
                        }
                    }

                    if let validationError = model.blockedHostValidationError {
                        Text(validationError)
                            .font(.caption)
                            .foregroundStyle(palette.danger.color)
                    }
                }
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader("Preview browser")
        }
    }

    @ViewBuilder
    private var computerUseSection: some View {
        Section {
            SettingsSymbolToggle(
                symbol: "desktopcomputer",
                label: "Computer use",
                subtitle: "Allow agents to see and use apps on the selected environments' computers. By default every app and foreground action is allowed without asking. A Mac also needs Accessibility and Screen Recording.",
                isOn: Binding(
                    get: { model.uniformEnableCua ?? true },
                    set: { value in Task { await model.setEnableCua(value) } }
                )
            )
            .disabled(model.isWriteDisabled)

            // PR #6859 / #6753: Strictly read-only Strict Input Guards row reflecting live host value.
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "desktopcomputer")
                    .font(.body)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(model.strictInputGuardsTitle)
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Spacer(minLength: 8)
                        Text(model.strictInputGuardsValueLabel)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Text(model.strictInputGuardsDescription)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.vertical, 4)
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(model.strictInputGuardsTitle), \(model.strictInputGuardsValueLabel)")
            .listRowBackground(palette.card.color)

            // Readiness & Emergency Stop Resume
            ForEach(model.targets) { target in
                if let readiness = target.computerUseReadiness {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(readiness.summary)
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                            Spacer()
                            if target.computerUseEmergencyStopped {
                                Button("Resume") {
                                    Task { await model.resumeComputerUse(environmentID: target.environmentID) }
                                }
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .buttonStyle(.settingsRowAction)
                                .disabled(model.isSaving)
                            }
                        }
                        ForEach(Array(readiness.steps.enumerated()), id: \.offset) { idx, step in
                            Text("\(idx + 1). \(step)")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    .padding(.vertical, 2)
                    .listRowBackground(palette.card.color)
                }
            }

            if !model.projectSelected {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Allowed apps")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    if model.allowedAppsEntries.isEmpty {
                        Text("No apps always allowed.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        ForEach(model.allowedAppsEntries) { item in
                            HStack(spacing: 12) {
                                Image(systemName: "desktopcomputer")
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.app)
                                        .font(.body)
                                        .foregroundStyle(palette.foreground.color)
                                    Text(item.environmentLabel)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer()
                                Button("Remove", role: .destructive) {
                                    Task { await model.removeAllowedApp(environmentID: item.environmentID, app: item.app) }
                                }
                                .font(.footnote.weight(.medium))
                                .buttonStyle(.settingsRowAction)
                                .disabled(model.isWriteDisabled)
                                .accessibilityLabel("Remove \(item.app)")
                            }
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                    }
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }

            DisclosureGroup("Advanced", isExpanded: $model.computerUseAdvancedExpanded) {
                SettingsSymbolToggle(
                    symbol: "desktopcomputer",
                    label: ServerBuiltInSkillName.computerUse.title,
                    subtitle: ServerBuiltInSkillName.computerUse.compactSubtitle,
                    isOn: Binding(
                        get: { model.computerUseSkillEnabled ?? true },
                        set: { value in Task { await model.setBuiltInSkill(.computerUse, enabled: value) } }
                    )
                )
                .disabled(model.isWriteDisabled)

                SettingsSymbolToggle(
                    symbol: "desktopcomputer",
                    label: ServerBuiltInSkillName.screenCode.title,
                    subtitle: ServerBuiltInSkillName.screenCode.compactSubtitle,
                    isOn: Binding(
                        get: { model.screenCodeSkillEnabled ?? true },
                        set: { value in Task { await model.setBuiltInSkill(.screenCode, enabled: value) } }
                    )
                )
                .disabled(model.isWriteDisabled)
            }
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader("Computer use")
        }
    }

    @ViewBuilder
    private var toolListingAndStandingInstructionsSections: some View {
        Section {
            ForEach(ServerAgentToolListing.allCases) { listing in
                SettingsMarkedChoiceRow(
                    choice: SettingsMarkedChoice(
                        id: listing.rawValue,
                        label: listing.label,
                        detail: listing.detail,
                        isSelected: model.uniformAgentToolListing == listing
                    )
                ) { Task { await model.setAgentToolListing(listing) } }
                .disabled(model.isWriteDisabled || model.projectSelected)
            }
        } header: {
            sectionHeader("GOAT tools agents see")
        }

        Section {
            VStack(alignment: .leading, spacing: 8) {
                Text("Put in front of the first message of every thread an agent launches here. Projects can replace them.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                TextField("Use sol for subagents. One topic per PR.", text: $standingInstructionsDraft, axis: .vertical)
                    .lineLimit(3...8)
                    .accessibilityLabel("Standing instructions")
                    .padding(10)
                    .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                    .disabled(model.isWriteDisabled)
                Button("Save standing instructions") {
                    Task { await model.setStandingInstructions(standingInstructionsDraft) }
                }
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .buttonStyle(.settingsRowAction)
                .disabled(model.isWriteDisabled)
            }
            .padding(.vertical, 4)
            .listRowBackground(palette.card.color)
        } header: {
            sectionHeader("Standing instructions")
        }
        .onAppear { standingInstructionsDraft = model.uniformStandingInstructions ?? "" }
        .onChange(of: model.uniformStandingInstructions) { _, next in
            if let next { standingInstructionsDraft = next }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}
