import SwiftUI

/// Writable Agent Behavior sections: Workspace/Terminal access, Built-in Skills, Final Confirm,
/// Response Streaming, Preview Browser & Blocked Hosts, Computer Use + Read-Only Strict Input Guards
/// (PR #6859 / #6753), GOAT Tools Listing, and Standing Instructions.
struct SettingsServerControlsAgentSections: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsServerControlsModel
    @State private var blockedHostInput = ""
    @State private var standingInstructionsDraft = ""

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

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
                Button(GoatL10n.sourceText("Reset", locale: effectiveLocale)) {
                    Task { await model.setAgentWorkspaceAccess(.off) }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .textCase(nil)
                .disabled(model.isWriteDisabled)
            }
        } footer: {
            Text(GoatL10n.sourceText("Explicit agent consent is also required. Off blocks new workspace calls.", locale: effectiveLocale))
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
                Button(GoatL10n.sourceText("Reset", locale: effectiveLocale)) {
                    Task { await model.setAgentTerminalAccess(.off) }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .textCase(nil)
                .disabled(model.isWriteDisabled)
            }
        } footer: {
            Text(GoatL10n.sourceText("Operate permits shell execution with the server's OS file and network authority. Off blocks new calls but does not stop running terminals.", locale: effectiveLocale))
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
                                choice: SettingsMarkedChoice(id: "on", label: GoatL10n.sourceText("On", locale: effectiveLocale), detail: GoatL10n.sourceText("Enable for this project.", locale: effectiveLocale), isSelected: isOn == true)
                            ) { Task { await model.setBuiltInSkill(skill, enabled: true) } }
                            .disabled(model.isWriteDisabled)
                            SettingsMarkedChoiceRow(
                                choice: SettingsMarkedChoice(id: "off", label: GoatL10n.sourceText("Off", locale: effectiveLocale), detail: GoatL10n.sourceText("Keep it out of the $ menu and turns.", locale: effectiveLocale), isSelected: isOn == false)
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
                                Text(isOn == nil ? GoatL10n.sourceText("Mixed", locale: effectiveLocale) : (isOn == true ? GoatL10n.sourceText("On", locale: effectiveLocale) : GoatL10n.sourceText("Off", locale: effectiveLocale)))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .listRowBackground(palette.card.color)
                    } else {
                        SettingsSymbolToggle(
                            symbol: "hammer",
                            label: skill.title,
                            subtitle: isOn == nil ? GoatL10n.sourceText("Mixed · \(skill.compactSubtitle)", locale: effectiveLocale) : skill.compactSubtitle,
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
                label: GoatL10n.sourceText("Final confirmation before external actions", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.", locale: effectiveLocale),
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
                label: GoatL10n.sourceText("Agent browser access", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Allow agents to use the in-app preview browser.", locale: effectiveLocale),
                isOn: Binding(
                    get: { model.uniformEnableAgentBrowserAccess ?? true },
                    set: { value in Task { await model.setEnableAgentBrowserAccess(value) } }
                )
            )
            .disabled(model.isWriteDisabled)

            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Blocked browser hosts", locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)

                if !model.supportsBlockedBrowserHosts {
                    Text(GoatL10n.sourceText("This computer does not block browser hosts for agents yet. Turn off Agent browser access to keep agents out of the browser.", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    Text(GoatL10n.sourceText("Agents cannot use these hosts or their subdomains. Select one environment to edit its list.", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)

                    if let hosts = model.blockedBrowserHosts {
                        ForEach(hosts, id: \.self) { host in
                            HStack {
                                Text(host)
                                    .font(.subheadline.monospaced())
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Button(GoatL10n.sourceText("Remove", locale: effectiveLocale), role: .destructive) {
                                    Task { await model.removeBlockedBrowserHost(host) }
                                }
                                .font(.footnote.weight(.medium))
                                .buttonStyle(.settingsRowAction)
                                .disabled(model.isWriteDisabled || model.projectSelected)
                                .accessibilityLabel(GoatL10n.sourceText("Remove \(host)", locale: effectiveLocale))
                            }
                        }

                        HStack(spacing: 8) {
                            TextField("example.com", text: $blockedHostInput)
                                .autocorrectionDisabled()
                                #if os(iOS)
                                .textInputAutocapitalization(.never)
                                .keyboardType(.URL)
                                #endif
                                .accessibilityLabel(GoatL10n.sourceText("Host to block", locale: effectiveLocale))
                                .padding(.horizontal, 10)
                                .frame(minHeight: 40)
                                .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                                )
                                .disabled(model.isWriteDisabled || model.projectSelected)
                            Button(GoatL10n.sourceText("Add host", locale: effectiveLocale)) {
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

            VStack(alignment: .leading, spacing: 4) {
                Text(GoatL10n.sourceText("Hide passwords and secrets in captures", locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(model.captureRedactionValueLabel)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(GoatL10n.sourceText("Changed on GOAT desktop or web.", locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.vertical, 4)
            .accessibilityElement(children: .combine)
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
                label: GoatL10n.sourceText("Computer use", locale: effectiveLocale),
                subtitle: GoatL10n.sourceText("Allow agents to see and use apps on the selected environments' computers. By default every app and foreground action is allowed without asking. A Mac also needs Accessibility and Screen Recording.", locale: effectiveLocale),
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

            // Readiness. The computer refuses `resume_computer_use` from a phone (phone_policy.rs, ResumeComputerUse).
            ForEach(model.targets) { target in
                if let readiness = target.computerUseReadiness {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(readiness.summary)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                        if target.computerUseEmergencyStopped {
                            Text(RemoteBrowserPhoneCopy.resumeOnComputer(surface: .desktop))
                                .font(.footnote)
                                .foregroundStyle(palette.foreground.color)
                                .fixedSize(horizontal: false, vertical: true)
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
                    Text(GoatL10n.sourceText("Allowed apps", locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    if model.allowedAppsEntries.isEmpty {
                        Text(GoatL10n.sourceText("No apps always allowed.", locale: effectiveLocale))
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
                                Button(GoatL10n.sourceText("Remove", locale: effectiveLocale), role: .destructive) {
                                    Task { await model.removeAllowedApp(environmentID: item.environmentID, app: item.app) }
                                }
                                .font(.footnote.weight(.medium))
                                .buttonStyle(.settingsRowAction)
                                .disabled(model.isWriteDisabled)
                                .accessibilityLabel(GoatL10n.sourceText("Remove \(item.app)", locale: effectiveLocale))
                            }
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        }
                    }
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }

            DisclosureGroup(GoatL10n.sourceText("Advanced", locale: effectiveLocale), isExpanded: $model.computerUseAdvancedExpanded) {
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
                Text(GoatL10n.sourceText("Put in front of the first message of every thread an agent launches here. Projects can replace them.", locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                TextField(GoatL10n.sourceText("Use sol for subagents. One topic per PR.", locale: effectiveLocale), text: $standingInstructionsDraft, axis: .vertical)
                    .lineLimit(3...8)
                    .accessibilityLabel(GoatL10n.sourceText("Standing instructions", locale: effectiveLocale))
                    .padding(10)
                    .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                    .disabled(model.isWriteDisabled)
                Button(GoatL10n.sourceText("Save standing instructions", locale: effectiveLocale)) {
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

    private func sectionHeader(_ text: GoatL10nSourceText) -> some View {
        Text(GoatL10n.sourceText(text, locale: effectiveLocale))
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }
}
