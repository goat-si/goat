import SwiftUI

// RN: SettingsConnectorsRouteScreen.tsx:94-448, 498-690.
struct SettingsConnectorDetails: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotConnectorsModel
    let connectors: [SettingsBotConnector]
    let bots: [SettingsConnectorBot]
    let grants: [SettingsConnectorGrant]
    let approvals: [SettingsConnectorApproval]
    let builtIns: [SettingsConnectorBuiltIn]
    @State private var selectedBotID: String?
    @State private var showCallback = false
    @State private var callbackState = ""
    @State private var callbackCode = ""

    private var selectedBot: SettingsConnectorBot? {
        bots.first { $0.id == selectedBotID } ?? bots.first
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            if bots.count > 1 {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader("BOT CONNECTOR SCOPE")
                    SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                        ForEach(bots) { bot in
                            let active = (selectedBot?.id == bot.id)
                            Button {
                                selectedBotID = bot.id
                            } label: {
                                SettingsOutlinedPillLabel(title: bot.name, selected: active)
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(active ? [.isSelected] : [])
                        }
                    }
                }
                .onAppear { if selectedBotID == nil { selectedBotID = bots.first?.id } }
            }

            if !approvals.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader("PENDING OWNER APPROVALS")
                    ForEach(approvals) { approval in
                        SettingsConnectorApprovalRow(model: model, approval: approval)
                    }
                }
            }

            // Installed connectors header row + Refresh pill (SettingsConnectors--default.png)
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    sectionHeader("INSTALLED CONNECTORS (\(connectors.count))")
                    Spacer(minLength: 8)
                    Button {
                        Task { await model.refresh() }
                    } label: {
                        SettingsOutlinedPillLabel(title: "Refresh")
                    }
                    .buttonStyle(.plain)
                    .disabled(model.busy)
                    .opacity(model.busy ? 0.55 : 1)
                }

                if connectors.isEmpty {
                    Text("No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop.")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(16)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.screen.color)
                        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                } else {
                    VStack(spacing: 10) {
                        ForEach(connectors) { connector in
                            SettingsConnectorItem(model: model, connector: connector, bot: selectedBot)
                        }
                    }
                }
            }

            // Built-in integrations: 4 separate 2-row cards (SettingsConnectors--default.png)
            if !builtIns.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader("BUILT-IN INTEGRATIONS")
                    VStack(spacing: 10) {
                        ForEach(builtIns) { item in
                            builtInCard(item)
                        }
                    }
                }
            }

            // Standing grants: standalone card per grant
            if !grants.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader("STANDING GRANTS")
                    VStack(spacing: 10) {
                        ForEach(grants) { grant in
                            HStack(alignment: .center, spacing: 10) {
                                SettingsConnectorBrandChip(id: grant.connectorID, small: true)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(grant.connectorID) · \(grant.action)")
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Text("\(grant.accountID) → \(grant.recipientOrTarget)")
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer(minLength: 8)
                                Button {
                                    Task { await model.perform(.revokeGrant(id: grant.id)) }
                                } label: {
                                    SettingsOutlinedPillLabel(title: "Revoke", compact: true)
                                }
                                .disabled(model.busy)
                                .opacity(model.busy ? 0.55 : 1)
                            }
                            .settingsPanelCard(palette, padding: 12)
                            .buttonStyle(.settingsRowAction)
                        }
                    }
                }
            }

            // Bottom standalone "Manual OAuth callback fallback" card (SettingsConnectors--default.png)
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .center, spacing: 8) {
                    Text("Manual OAuth callback fallback")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Button {
                        showCallback.toggle()
                    } label: {
                        SettingsOutlinedPillLabel(title: showCallback ? "Hide" : "Open")
                    }
                    .buttonStyle(.plain)
                }

                if showCallback {
                    TextField("OAuth state", text: $callbackState)
                        .settingsBorderedInput()
                    TextField("Authorization code", text: $callbackCode)
                        .settingsBorderedInput()
                    let canSubmit = !model.busy
                        && !callbackState.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        && !callbackCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    Button {
                        Task {
                            let saved = await model.perform(.completeOAuth(
                                state: callbackState.trimmingCharacters(in: .whitespacesAndNewlines),
                                code: callbackCode.trimmingCharacters(in: .whitespacesAndNewlines)
                            ))
                            if saved {
                                callbackState = ""
                                callbackCode = ""
                                showCallback = false
                            }
                        }
                    } label: {
                        SettingsPrimaryPillLabel(title: "Complete sign-in")
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSubmit)
                    .opacity(canSubmit ? 1 : 0.5)
                }
            }
            .settingsPanelCard(palette)
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.caption.weight(.semibold))
            .tracking(0.5)
            .foregroundStyle(palette.foregroundMuted.color)
    }

    private func builtInCard(_ item: SettingsConnectorBuiltIn) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 10) {
                SettingsConnectorBrandChip(id: item.platform)
                Text(item.displayName)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                SettingsBadgePill(text: "Built-in", tone: .neutral)
            }
            HStack(alignment: .center, spacing: 8) {
                SettingsBadgePill(
                    text: item.connected ? "Connected" : "Not connected",
                    tone: item.connected ? .success : .neutral
                )
                Spacer(minLength: 8)
                if model.canOpenBuiltIn(platform: item.platform) {
                    Button {
                        model.openBuiltIn(platform: item.platform)
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: item.platform == "github" ? "Open Source Control" : "Open Channels"
                        )
                    }
                }
            }
        }
        .settingsPanelCard(palette)
        .buttonStyle(.settingsRowAction)
    }
}

struct SettingsConnectorItem: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotConnectorsModel
    let connector: SettingsBotConnector
    let bot: SettingsConnectorBot?
    @State private var showSecret = false
    @State private var slotName = "oauth_client_id"
    @State private var secret = ""
    @State private var saved = false

    private var pending: Bool { connector.onboardingState == "pending_approval" }

    private var status: String {
        switch connector.onboardingState {
        case "pending_approval": "Pending approval"
        case "needs_auth": "Needs sign-in"
        default:
            if connector.health == "needs_auth" { "Needs sign-in" }
            else if connector.onboardingState == "needs_reconsent" { "Needs re-consent" }
            else if connector.onboardingState == "connected" { "Connected" }
            else { connector.enabled ? "Active" : "Disabled" }
        }
    }

    private var statusTone: SettingsBadgePill.Tone {
        switch status {
        case "Connected", "Active": .success
        case "Needs sign-in", "Needs re-consent", "Pending approval": .warning
        default: .neutral
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 10) {
                SettingsConnectorBrandChip(id: connector.id, preset: connector.catalogPresetID)
                VStack(alignment: .leading, spacing: 2) {
                    Text(connector.displayName)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    if let detail = connector.healthDetail, !detail.isEmpty {
                        Text(detail)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                SettingsBadgePill(text: status, tone: statusTone)
            }

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                if connector.onboardingState == "needs_reconsent" {
                    Button {
                        Task { await model.perform(.reconsent(id: connector.id, expectedSurfaceHash: connector.surfaceHash ?? "")) }
                    } label: {
                        SettingsPrimaryPillLabel(title: "Approve", compact: true)
                    }
                    .disabled(model.busy)
                }

                if connector.oauthSupported {
                    if model.canStartOAuth {
                        Button {
                            Task { await model.perform(.startOAuth(server: connector.id, mobileScheme: model.callbackScheme)) }
                        } label: {
                            SettingsPrimaryPillLabel(
                                title: connector.onboardingState == "connected" ? "Re-authenticate" : "Sign in",
                                compact: true
                            )
                        }
                        .disabled(model.busy || pending)
                    }
                    if connector.onboardingState == "connected" {
                        Button {
                            Task { await model.perform(.revokeOAuth(server: connector.id)) }
                        } label: {
                            SettingsOutlinedPillLabel(title: "Sign out", compact: true)
                        }
                        .disabled(model.busy || pending)
                    }
                }

                Button {
                    Task { await model.toggle(connector) }
                } label: {
                    SettingsOutlinedPillLabel(title: connector.enabled ? "Disable" : "Enable", compact: true)
                }
                .disabled(model.busy || pending)

                Button {
                    showSecret.toggle()
                } label: {
                    SettingsOutlinedPillLabel(title: showSecret ? "Hide secret" : "Set secret", compact: true)
                }
                .disabled(model.busy)
            }

            if connector.oauthSupported && !model.canStartOAuth {
                Text("Sign-in is not available for this app build. Use the production app or the manual callback below.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let bot {
                let currentAccess = bot.connectorAccess[connector.id] ?? bot.defaultAccess
                VStack(alignment: .leading, spacing: 6) {
                    Text("\(bot.name) access:")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    SettingsWrapFlowLayout(spacing: 6, lineSpacing: 6) {
                        accessPill(title: "Off", value: .off, current: currentAccess, bot: bot)
                        accessPill(title: "Read", value: .readOnly, current: currentAccess, bot: bot)
                        accessPill(title: "Read & Write", value: .readWrite, current: currentAccess, bot: bot)
                    }
                }
            }

            if showSecret {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Write-only vault secret (never shown again)")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextField("Secret slot name", text: $slotName)
                        .settingsBorderedInput(useScreenBackground: false)
                    SecureField("Enter secret value", text: Binding(get: { secret }, set: { secret = $0; saved = false }))
                        .settingsBorderedInput(useScreenBackground: false)
                    if saved {
                        Text("Stored securely.")
                            .font(.caption)
                            .foregroundStyle(palette.statusOnline.color)
                    }
                    HStack {
                        Spacer()
                        let canSave = !model.busy && !secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        Button {
                            Task {
                                let stored = await model.perform(.saveSecret(
                                    connectorID: connector.id,
                                    slotName: slotName.trimmingCharacters(in: .whitespacesAndNewlines),
                                    value: secret.trimmingCharacters(in: .whitespacesAndNewlines)
                                ))
                                if stored {
                                    secret = ""
                                    saved = true
                                }
                            }
                        } label: {
                            SettingsPrimaryPillLabel(title: "Save secret", compact: true)
                        }
                        .disabled(!canSave)
                        .opacity(canSave ? 1 : 0.5)
                    }
                }
                .padding(12)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
        }
        .settingsPanelCard(palette)
        // Preserve button isolation when hosted inside a List (SettingsRowButtonIsolationTests).
        .buttonStyle(.settingsRowAction)
    }

    private func accessPill(
        title: String,
        value: SettingsConnectorAccess,
        current: SettingsConnectorAccess,
        bot: SettingsConnectorBot
    ) -> some View {
        Button {
            Task { await model.perform(.setBotAccess(botID: bot.id, connectorID: connector.id, access: value)) }
        } label: {
            SettingsOutlinedPillLabel(title: title, selected: current == value, compact: true)
        }
        .disabled(model.busy)
        .accessibilityAddTraits(current == value ? [.isSelected] : [])
    }
}

struct SettingsConnectorApprovalRow: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotConnectorsModel
    let approval: SettingsConnectorApproval

    private var approveLabel: String {
        if case .draft = approval.details { return "Approve & send" }
        return "Approve & install"
    }

    private var titleText: String {
        switch approval.details {
        case let .install(name, _, _, _, _, _, _, _, _): "Approve install: \(name)"
        case .draft: "Email Draft-to-Send approval"
        }
    }

    private var badgeText: String {
        if case .draft = approval.details { return "Enforced even at Full Access" }
        return "Human approval required"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                SettingsConnectorBrandChip(id: approval.connectorID)
                VStack(alignment: .leading, spacing: 4) {
                    Text(titleText)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    SettingsBadgePill(text: badgeText, tone: .warning)
                }
                Spacer(minLength: 4)
            }

            if let origin = approval.origin {
                SettingsBadgePill(text: origin.displayText, tone: .neutral)
            }

            switch approval.details {
            case let .install(_, serverURL, command, arguments, domains, scopes, read, write, send):
                VStack(alignment: .leading, spacing: 4) {
                    if let serverURL { Text(serverURL) }
                    if let command { Text("Command: \(([command] + arguments).joined(separator: " "))").font(.caption.monospaced()) }
                    Text("Domains: \(domains.isEmpty ? "None" : domains.joined(separator: ", "))")
                    if !scopes.isEmpty { Text("Scopes: \(scopes.joined(separator: ", "))") }
                    Text("Tools: \(read.count) read, \(write.count) write, \(send.count) external send")
                }
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            case let .draft(from, to, cc, bcc, subject, body, attachments):
                VStack(alignment: .leading, spacing: 4) {
                    Text("From: \(from)")
                    Text("To: \(to.joined(separator: ", "))")
                    if !cc.isEmpty { Text("Cc: \(cc.joined(separator: ", "))") }
                    if !bcc.isEmpty { Text("Bcc: \(bcc.joined(separator: ", "))") }
                    if !attachments.isEmpty { Text("Attachments: \(attachments.joined(separator: ", "))") }
                }
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)

                VStack(alignment: .leading, spacing: 6) {
                    Text(subject)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(body)
                        .font(.subheadline)
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }

            HStack(spacing: 8) {
                Spacer(minLength: 8)
                Button {
                    Task { await decide(false) }
                } label: {
                    SettingsOutlinedPillLabel(title: "Deny", compact: true)
                }
                .disabled(model.busy)

                Button {
                    Task { await decide(true) }
                } label: {
                    SettingsPrimaryPillLabel(title: approveLabel, compact: true)
                }
                .disabled(model.busy)
            }
        }
        .settingsPanelCard(palette)
        // Preserve button isolation when hosted inside a List (SettingsRowButtonIsolationTests).
        .buttonStyle(.settingsRowAction)
    }

    private func decide(_ approve: Bool) async {
        await model.perform(.decideApproval(id: approval.id, hash: approval.hash, approve: approve))
    }
}
