import SwiftUI

struct SettingsConnectorDetailControls: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let connector: SettingsBotConnector
    @State private var instructions = ""
    /// What the computer had when the text was filled in.
    @State private var savedInstructions = ""
    /// Next to Save, where the person looks. The page shows its errors at the top.
    @State private var instructionsNotice: String?
    @State private var accountID = ""
    @State private var accountLabel = ""
    @State private var removing: SettingsConnectorAccount?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            instructionsSection
            accountsSection
            toolPermissionsSection
        }
        .padding(.top, 8)
        .onChange(of: connector.customInstructions ?? "", initial: true) { _, current in
            // Words being typed stay. Save then says that the computer has others.
            guard instructions == savedInstructions else { return }
            instructions = current
            savedInstructions = current
        }
    }

    private var instructionsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(SettingsConnectorL10n.instructions(effectiveLocale))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            Text(SettingsConnectorL10n.instructionsHint(effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            TextEditor(text: $instructions)
                .font(.subheadline)
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: 84)
                .settingsBorderedInput(useScreenBackground: false)
            HStack {
                Spacer(minLength: 8)
                Button {
                    let text = instructions
                    Task {
                        switch await model.saveInstructions(text, connectorID: connector.id, editedFrom: savedInstructions) {
                        case .saved(let stored):
                            if instructions == text { instructions = stored }
                            savedInstructions = stored
                            instructionsNotice = nil
                        case .changedElsewhere(let current):
                            savedInstructions = current
                            instructionsNotice = SettingsConnectorL10n.instructionsChanged(effectiveLocale)
                        case .failed: instructionsNotice = model.error
                        }
                    }
                } label: {
                    SettingsPrimaryPillLabel(title: SettingsConnectorL10n.save(effectiveLocale), compact: true)
                }
                .buttonStyle(.plain)
                .disabled(model.busy)
            }
            if let instructionsNotice {
                Text(instructionsNotice)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var accountsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(SettingsConnectorL10n.accounts(effectiveLocale))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            ForEach(connector.accounts) { account in
                HStack(alignment: .center, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(account.label)
                            .font(.subheadline)
                            .foregroundStyle(palette.foreground.color)
                        Text(account.id)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer(minLength: 4)
                    if account.isDefault {
                        SettingsBadgePill(text: SettingsConnectorL10n.defaultAccount(effectiveLocale), tone: .neutral)
                    } else {
                        Button {
                            Task {
                                _ = await model.performDetail(.updateConnector(
                                    connectorID: connector.id, customInstructions: nil,
                                    accountAction: .setDefault(accountID: account.id)
                                ))
                            }
                        } label: {
                            SettingsOutlinedPillLabel(title: SettingsConnectorL10n.setDefault(effectiveLocale), compact: true)
                        }
                        .buttonStyle(.plain)
                    }
                    if account.needsSignIn {
                        SettingsBadgePill(text: SettingsConnectorL10n.needsSignIn(effectiveLocale), tone: .warning)
                    }
                    Button { removing = account } label: {
                        SettingsOutlinedPillLabel(title: SettingsConnectorL10n.remove(effectiveLocale), compact: true)
                    }
                    .buttonStyle(.plain)
                }
                .disabled(model.busy)
                .frame(minHeight: 44)
            }
            HStack(spacing: 8) {
                TextField(SettingsConnectorL10n.accountID(effectiveLocale), text: $accountID)
                    .settingsBorderedInput(useScreenBackground: false)
                TextField(SettingsConnectorL10n.accountLabel(effectiveLocale), text: $accountLabel)
                    .settingsBorderedInput(useScreenBackground: false)
            }
            Button {
                let id = accountID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                let label = accountLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? id : accountLabel.trimmingCharacters(in: .whitespacesAndNewlines)
                Task {
                    guard !id.isEmpty else { return }
                    if await model.performDetail(.updateConnector(connectorID: connector.id, customInstructions: nil, accountAction: .addOrRename(accountID: id, label: label))) {
                        accountID = ""
                        accountLabel = ""
                    }
                }
            } label: {
                SettingsOutlinedPillLabel(title: SettingsConnectorL10n.addAccount(effectiveLocale), compact: true)
            }
            .buttonStyle(.plain)
            .disabled(model.busy || accountID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .confirmationDialog(
            removing.map { "\($0.label) (\($0.id))" } ?? "", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
            titleVisibility: .visible, presenting: removing
        ) { account in
            Button(SettingsConnectorL10n.remove(effectiveLocale), role: .destructive) {
                Task {
                    _ = await model.performDetail(.updateConnector(
                        connectorID: connector.id, customInstructions: nil, accountAction: .remove(accountID: account.id)
                    ))
                }
            }
        }
    }

    private var toolPermissionsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(SettingsConnectorL10n.toolPermissions(effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(SettingsConnectorL10n.toolSummary(effectiveLocale, tools: connector.connectorTools.count, ask: askCount))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            ForEach(connector.connectorTools) { tool in
                toolRow(tool)
            }
            if !connector.botReadOnlyAllows.isEmpty {
                Divider().overlay(palette.border.color)
                Text(SettingsConnectorL10n.botAllows(effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(SettingsConnectorL10n.botAllowsHint(effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                ForEach(connector.botReadOnlyAllows) { allow in
                    HStack(spacing: 8) {
                        Text("\(allow.botID) · \(allow.accountID) · \(allow.toolName)")
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(2)
                        Spacer(minLength: 4)
                        Button {
                            Task { _ = await model.performDetail(.revokeBotReadOnlyAllow(allow)) }
                        } label: {
                            SettingsOutlinedPillLabel(title: SettingsConnectorL10n.revoke(effectiveLocale), compact: true)
                        }
                        .buttonStyle(.plain)
                        .disabled(model.busy)
                    }
                    .frame(minHeight: 44)
                }
            }
        }
    }

    private func toolRow(_ tool: SettingsConnectorToolSummary) -> some View {
        let storedTier = connector.toolTiers.first(where: { $0.toolName == tool.toolName })?.tier
        let currentTier = storedTier ?? effectiveDefaultTier(for: tool)
        return HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(tool.toolName)
                    .font(.caption.monospaced().weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                Text(actionClassLabel(tool.actionClass))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer(minLength: 4)
            Menu {
                if storedTier != nil {
                    Button(SettingsConnectorL10n.hostDefaults(effectiveLocale)) {
                        Task { _ = await model.performDetail(.setToolTier(connectorID: connector.id, toolName: tool.toolName, tier: nil)) }
                    }
                }
                Button(SettingsConnectorL10n.alwaysAllow(effectiveLocale)) {
                    Task { _ = await model.performDetail(.setToolTier(connectorID: connector.id, toolName: tool.toolName, tier: "always_allow")) }
                }
                .disabled(tool.actionClass != "read_only")
                Button(SettingsConnectorL10n.autoReview(effectiveLocale)) {
                    Task { _ = await model.performDetail(.setToolTier(connectorID: connector.id, toolName: tool.toolName, tier: "auto_review")) }
                }
                Button(SettingsConnectorL10n.ask(effectiveLocale)) {
                    Task { _ = await model.performDetail(.setToolTier(connectorID: connector.id, toolName: tool.toolName, tier: "needs_approval")) }
                }
                Button(SettingsConnectorL10n.blocked(effectiveLocale)) {
                    Task { _ = await model.performDetail(.setToolTier(connectorID: connector.id, toolName: tool.toolName, tier: "blocked")) }
                }
            } label: {
                SettingsOutlinedPillLabel(title: SettingsConnectorL10n.tier(currentTier, effectiveLocale), compact: true)
            }
            .disabled(model.busy)
        }
        .frame(minHeight: 52)
    }

    private var askCount: Int {
        connector.connectorTools.filter { effectiveDefaultTier(for: $0) == "needs_approval" }.count
    }

    private func effectiveDefaultTier(for tool: SettingsConnectorToolSummary) -> String {
        if let tier = connector.toolTiers.first(where: { $0.toolName == tool.toolName })?.tier { return tier }
        if tool.actionClass == "read_only" { return "always_allow" }
        if let tier = connector.defaultWriteTier { return tier }
        if tool.actionClass == "external_send" || tool.actionClass == "high_risk_one_shot" { return "needs_approval" }
        return "host_default"
    }

    private func actionClassLabel(_ value: String) -> String {
        switch value {
        case "read_only": return SettingsConnectorL10n.readOnly(effectiveLocale)
        case "write": return SettingsConnectorL10n.write(effectiveLocale)
        case "external_send": return SettingsConnectorL10n.externalSend(effectiveLocale)
        case "high_risk_one_shot": return SettingsConnectorL10n.highRisk(effectiveLocale)
        default: return value
        }
    }
}

/// One setting for every connector on the computer (web ToolApprovalTierPicker.tsx DefaultWriteTierControl).
struct SettingsConnectorDefaultWriteTier: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let tier: String?

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(alignment: .center, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(SettingsConnectorL10n.defaultWrite(locale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(SettingsConnectorL10n.defaultWriteHint(locale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Menu {
                ForEach(["host_default", "needs_approval", "auto_review"], id: \.self) { choice in
                    Button(SettingsConnectorL10n.tier(choice, locale)) {
                        Task { _ = await model.performDetail(.setDefaultWriteTier(choice == "host_default" ? nil : choice)) }
                    }
                }
            } label: {
                SettingsOutlinedPillLabel(title: SettingsConnectorL10n.tier(tier ?? "host_default", locale), compact: true)
            }
            .disabled(model.busy)
            .accessibilityLabel(SettingsConnectorL10n.defaultWrite(locale))
            .accessibilityValue(SettingsConnectorL10n.tier(tier ?? "host_default", locale))
        }
        .settingsPanelCard(palette, padding: 12)
    }
}
