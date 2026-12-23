import SwiftUI

// RN: SettingsConnectorsRouteScreen.tsx:94-448, 498-690.
struct SettingsConnectorDetails: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let connectors: [SettingsBotConnector]
    let bots: [SettingsConnectorBot]
    let grants: [SettingsConnectorGrant]
    let approvals: [SettingsConnectorApproval]
    let builtIns: [SettingsConnectorBuiltIn]
    @State private var selectedBotID: String?
    @State private var showCallback = false
    @State private var callbackURL = ""

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var selectedBot: SettingsConnectorBot? {
        bots.first { $0.id == selectedBotID } ?? bots.first
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            if bots.count > 1 {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader(SettingsConnectorText.botScope.string(effectiveLocale))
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
                    sectionHeader(SettingsConnectorText.pendingApprovals.string(effectiveLocale))
                    ForEach(approvals) { approval in
                        SettingsConnectorApprovalRow(model: model, approval: approval)
                    }
                }
            }

            // Installed connectors header row + Refresh pill (SettingsConnectors--default.png)
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    sectionHeader(SettingsConnectorText.installed.format(effectiveLocale, connectors.count))
                    Spacer(minLength: 8)
                    Button {
                        Task { await model.refresh() }
                    } label: {
                        SettingsOutlinedPillLabel(title: GoatL10n.string(.actionRefresh, locale: effectiveLocale))
                    }
                    .buttonStyle(.plain)
                    .disabled(model.busy)
                    .opacity(model.busy ? 0.55 : 1)
                }

                if connectors.isEmpty {
                    Text(SettingsConnectorText.installedEmpty.string(effectiveLocale))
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
                        SettingsConnectorDefaultWriteTier(model: model, tier: connectors.first?.defaultWriteTier)
                        ForEach(connectors) { connector in
                            SettingsConnectorItem(model: model, connector: connector, bot: selectedBot)
                        }
                    }
                }
            }

            // Built-in integrations: 4 separate 2-row cards (SettingsConnectors--default.png)
            if !builtIns.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    sectionHeader(SettingsConnectorText.builtInSection.string(effectiveLocale))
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
                    sectionHeader(SettingsConnectorText.standingGrants.string(effectiveLocale))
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
                                    SettingsOutlinedPillLabel(title: SettingsConnectorL10n.revoke(effectiveLocale), compact: true)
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

            // Bottom standalone callback paste fallback.
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .center, spacing: 8) {
                    Text(SettingsConnectorL10n.callbackTitle(effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Button {
                        showCallback.toggle()
                    } label: {
                        SettingsOutlinedPillLabel(title: showCallback ? SettingsConnectorL10n.hide(effectiveLocale) : SettingsConnectorL10n.details(effectiveLocale))
                    }
                    .buttonStyle(.plain)
                }

                if showCallback {
                    Text(SettingsConnectorL10n.callbackExplanation(effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                    TextField(SettingsConnectorL10n.callbackPlaceholder(effectiveLocale), text: $callbackURL)
                        .settingsBorderedInput()
                    Button {
                        Task {
                            let saved = await model.submitCallbackURL(callbackURL)
                            if saved {
                                callbackURL = ""
                                showCallback = false
                            }
                        }
                    } label: {
                        SettingsPrimaryPillLabel(title: SettingsConnectorL10n.complete(effectiveLocale))
                    }
                    .buttonStyle(.plain)
                    .disabled(model.busy || callbackURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .opacity(model.busy || callbackURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? 0.5 : 1)
                }
            }
            .settingsPanelCard(palette)
            .onChange(of: showCallback) { _, visible in
                if !visible { callbackURL = "" }
            }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.caption.weight(.semibold))
            .textCase(.uppercase)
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
                SettingsBadgePill(text: SettingsConnectorText.builtIn.string(effectiveLocale), tone: .neutral)
            }
            HStack(alignment: .center, spacing: 8) {
                SettingsBadgePill(
                    text: (item.connected ? SettingsConnectorText.connected : .notConnected).string(effectiveLocale),
                    tone: item.connected ? .success : .neutral
                )
                Spacer(minLength: 8)
                if model.canOpenBuiltIn(platform: item.platform) {
                    Button {
                        model.openBuiltIn(platform: item.platform)
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: (item.platform == "github" ? ConnectAppsText.openSourceControl : .openChannels).string(effectiveLocale)
                        )
                    }
                }
            }
        }
        .settingsPanelCard(palette)
        .buttonStyle(.settingsRowAction)
    }
}

/// The computer the page shows, with a choice when several are paired.
struct SettingsConnectorComputerSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotConnectorsModel

    var body: some View {
        if !model.computers.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                Text(SettingsConnectorText.computer.string())
                    .font(.caption.weight(.semibold))
                    .textCase(.uppercase)
                    .tracking(0.5)
                    .foregroundStyle(palette.foregroundMuted.color)
                if model.computers.count == 1, let computer = model.computers.first {
                    Label(Self.title(computer), systemImage: "desktopcomputer")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                } else {
                    SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                        ForEach(model.computers) { computer in
                            let active = computer.id == model.selectedComputerID
                            Button {
                                Task { await model.selectComputer(computer.id) }
                            } label: {
                                SettingsOutlinedPillLabel(title: Self.title(computer), selected: active)
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(active ? [.isSelected] : [])
                        }
                    }
                }
            }
        }
    }

    static func title(_ computer: SettingsConnectorComputer) -> String {
        computer.connected ? computer.label : SettingsConnectorText.computerOffline.format(GoatL10n.activeLocale, computer.label)
    }
}

/// A connector's state in one label. Only a verified, healthy connector reads "Connected" (web ConnectorsHubSection.tsx
/// `statusLabelKey`; Failed and Expired have their own label here).
enum SettingsConnectorStatus: Equatable {
    case pendingApproval, needsReconsent, needsSignIn, failed, expired, disabled
    case refused, unreachable, degraded, stopped, connected, settingUp, unknown

    init(_ connector: SettingsBotConnector) {
        let state = connector.onboardingState, health = connector.health
        self = if state == "pending_approval" { .pendingApproval }
            else if state == "needs_reconsent" || health == "needs_reconsent" { .needsReconsent }
            else if state == "failed" { .failed }
            else if state == "expired" { .expired }
            else if state == "needs_auth" || health == "needs_auth" { .needsSignIn }
            else if state == "disabled" || !connector.enabled { .disabled }
            else if ["draft", "installing", "auth_in_progress", "verifying"].contains(state) { .settingUp }
            else {
                switch health {
                case "refused": .refused
                case "unreachable": .unreachable
                case "degraded": .degraded
                case "stopped": .stopped
                case "healthy" where state == "connected": .connected
                default: .unknown
                }
            }
    }

    var label: String { text.string() }

    private var text: SettingsConnectorText {
        switch self {
        case .pendingApproval: .statusPending
        case .needsReconsent: .statusReconsent
        case .needsSignIn: .statusNeedsSignIn
        case .failed: .statusFailed
        case .expired: .statusExpired
        case .disabled: .statusDisabled
        case .refused: .statusRefused
        case .unreachable: .statusUnreachable
        case .degraded: .statusDegraded
        case .stopped: .statusStopped
        case .connected: .connected
        case .settingUp: .statusSettingUp
        case .unknown: .statusUnknown
        }
    }

    var tone: SettingsBadgePill.Tone {
        switch self {
        case .connected: .success
        case .failed, .refused: .danger
        case .pendingApproval, .needsReconsent, .needsSignIn, .expired, .unreachable, .degraded: .warning
        case .disabled, .stopped, .settingUp, .unknown: .neutral
        }
    }
}

struct SettingsConnectorItem: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    let connector: SettingsBotConnector
    let bot: SettingsConnectorBot?
    @State private var showSecret = false
    @State private var slotName = "oauth_client_id"
    @State private var secret = ""
    @State private var saved = false
    @State private var showDetails = false

    private var pending: Bool { connector.onboardingState == "pending_approval" }

    private var status: SettingsConnectorStatus { SettingsConnectorStatus(connector) }
    private var usesGoogleClient: Bool { ConnectAppsGoogle.isWorkspaceApp(connectorID: connector.id, presetID: connector.catalogPresetID) }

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
                SettingsBadgePill(text: status.label, tone: status.tone)
            }

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                if status == .needsReconsent {
                    Button {
                        Task { await model.perform(.reconsent(id: connector.id, expectedSurfaceHash: connector.surfaceHash ?? "")) }
                    } label: {
                        SettingsPrimaryPillLabel(title: SettingsConnectorText.approve.string(), compact: true)
                    }
                    .disabled(model.busy)
                }

                if connector.oauthSupported {
                    if model.canSignIn(connector.id) {
                        Button {
                            Task { await model.perform(.startOAuth(server: connector.id, mobileScheme: model.callbackScheme)) }
                        } label: {
                            SettingsPrimaryPillLabel(
                                title: (connector.onboardingState == "connected" ? SettingsConnectorText.reauthenticate : .signIn).string(),
                                compact: true
                            )
                        }
                        .disabled(model.busy || pending)
                    }
                    if connector.onboardingState == "connected" {
                        Button {
                            Task { await model.perform(.revokeOAuth(server: connector.id)) }
                        } label: {
                            SettingsOutlinedPillLabel(title: SettingsConnectorText.signOut.string(), compact: true)
                        }
                        .disabled(model.busy || pending)
                    }
                }

                Button {
                    Task { await model.toggle(connector) }
                } label: {
                    SettingsOutlinedPillLabel(title: (connector.enabled ? SettingsConnectorText.disable : .enable).string(), compact: true)
                }
                .disabled(model.busy || pending)

                Button {
                    if usesGoogleClient { model.showGoogleSetup(connector.id) } else { showSecret.toggle() }
                } label: {
                    let text: SettingsConnectorText = usesGoogleClient ? .googleSetup : showSecret ? .hideSecret : .setSecret
                    SettingsOutlinedPillLabel(title: text.string(), compact: true)
                }
                .disabled(model.busy)

                Button {
                    showDetails.toggle()
                } label: {
                    let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                    SettingsOutlinedPillLabel(
                        title: showDetails ? SettingsConnectorL10n.hideDetails(locale) : SettingsConnectorL10n.showDetails(locale), compact: true
                    )
                }
            }

            if connector.oauthSupported && !model.canStartOAuth {
                Text(SettingsConnectorText.signInUnavailable.string())
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let bot {
                let currentAccess = bot.connectorAccess[connector.id] ?? bot.defaultAccess
                VStack(alignment: .leading, spacing: 6) {
                    Text(SettingsConnectorText.botAccess.format(GoatL10n.activeLocale, bot.name))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    SettingsWrapFlowLayout(spacing: 6, lineSpacing: 6) {
                        accessPill(title: SettingsConnectorText.accessOff.string(), value: .off, current: currentAccess, bot: bot)
                        accessPill(title: SettingsConnectorText.accessRead.string(), value: .readOnly, current: currentAccess, bot: bot)
                        accessPill(title: SettingsConnectorText.accessReadWrite.string(), value: .readWrite, current: currentAccess, bot: bot)
                    }
                }
            }

            if showDetails { SettingsConnectorDetailControls(model: model, connector: connector) }

            if showSecret {
                VStack(alignment: .leading, spacing: 10) {
                    Text(SettingsConnectorText.secretNote.string())
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextField(SettingsConnectorText.secretSlot.string(), text: $slotName)
                        .settingsBorderedInput(useScreenBackground: false)
                    SecureField(SettingsConnectorText.secretValue.string(), text: Binding(get: { secret }, set: { secret = $0; saved = false }))
                        .settingsBorderedInput(useScreenBackground: false)
                    if saved {
                        Text(SettingsConnectorText.secretStored.string())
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
                            SettingsPrimaryPillLabel(title: SettingsConnectorText.secretSave.string(), compact: true)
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

    var approveLabel: String {
        switch approval.details {
        case .install: SettingsConnectorText.approveInstall.string()
        case .draft: SettingsConnectorText.approveSend.string()
        case .externalAction: SettingsConnectorText.allowOnce.string()
        }
    }

    var titleText: String {
        switch approval.details {
        case let .install(name, _, _, _, _, _, _, _, _): SettingsConnectorText.titleInstall.format(GoatL10n.activeLocale, name)
        case .draft: SettingsConnectorText.titleDraft.string()
        case let .externalAction(action): SettingsConnectorText.titleAction.format(GoatL10n.activeLocale, action.toolName)
        }
    }

    var badgeText: String {
        switch approval.details {
        case .install: SettingsConnectorText.badgeHuman.string()
        case .draft: SettingsConnectorText.badgeEnforced.string()
        case let .externalAction(action):
            switch action.actionClass {
            case "read_only": SettingsConnectorL10n.readOnly(GoatL10n.activeLocale)
            case "write": SettingsConnectorL10n.write(GoatL10n.activeLocale)
            case "external_send": SettingsConnectorL10n.externalSend(GoatL10n.activeLocale)
            case "high_risk_one_shot": SettingsConnectorL10n.highRisk(GoatL10n.activeLocale)
            default: SettingsConnectorText.badgeHuman.string()
            }
        }
    }

    /// The wider approvals this card offers, besides allowing the call once (ConnectorApprovalCard.tsx:79-81).
    var standingChoices: [(label: String, scope: SettingsConnectorApprovalDecisionScope)] {
        guard case let .externalAction(action) = approval.details else { return [] }
        return action.allowedScopes.compactMap { scope in
            switch scope {
            case .once: nil
            case .standingGrantExact: action.target.map { (SettingsConnectorText.alwaysTarget.format(GoatL10n.activeLocale, $0), scope) }
            case .alwaysForThisBotReadOnly: (SettingsConnectorText.alwaysBot.string(), scope)
            }
        }
    }

    /// Why the host held a tool call (web `externalActionReason`).
    static func heldReason(_ reason: String) -> String {
        switch reason {
        case "needs_approval": SettingsConnectorText.heldAsk.string()
        case "auto_review_escalated": SettingsConnectorText.heldReview.string()
        case "external_send": SettingsConnectorText.heldExternal.string()
        case "high_risk_one_shot": SettingsConnectorText.heldRisk.string()
        case "protected_action": SettingsConnectorText.heldProtected.string()
        case "": SettingsConnectorText.heldDefault.string()
        default: SettingsConnectorText.heldOther.format(GoatL10n.activeLocale, reason)
        }
    }

    private func line(_ text: SettingsConnectorText, _ values: String...) -> String {
        values.count == 2 ? text.format(GoatL10n.activeLocale, values[0], values[1]) : text.format(GoatL10n.activeLocale, values[0])
    }

    private func originText(_ origin: SettingsConnectorApprovalOrigin) -> String {
        guard let bot = origin.botName, !bot.isEmpty else { return line(.requestedThread, origin.threadID) }
        return line(.requestedBy, bot, origin.role ?? "subagent")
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
                SettingsBadgePill(text: originText(origin), tone: .neutral)
            }

            switch approval.details {
            case let .install(_, serverURL, command, arguments, domains, scopes, read, write, send):
                VStack(alignment: .leading, spacing: 4) {
                    if let serverURL { Text(serverURL) }
                    if let command { Text(line(.command, ([command] + arguments).joined(separator: " "))).font(.caption.monospaced()) }
                    Text(line(.domains, domains.isEmpty ? SettingsConnectorText.noDomains.string() : domains.joined(separator: ", ")))
                    if !scopes.isEmpty { Text(line(.scopes, scopes.joined(separator: ", "))) }
                    Text(SettingsConnectorText.toolCounts.format(GoatL10n.activeLocale, read.count, write.count, send.count))
                }
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            case let .draft(from, to, cc, bcc, subject, body, attachments):
                VStack(alignment: .leading, spacing: 4) {
                    Text(line(.from, from))
                    Text(line(.to, to.joined(separator: ", ")))
                    if !cc.isEmpty { Text(line(.cc, cc.joined(separator: ", "))) }
                    if !bcc.isEmpty { Text(line(.bcc, bcc.joined(separator: ", "))) }
                    if !attachments.isEmpty { Text(line(.attachments, attachments.joined(separator: ", "))) }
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
            case let .externalAction(action):
                externalActionDetails(action)
            }

            ForEach(standingChoices, id: \.scope) { choice in
                Button {
                    Task { await model.perform(.approveAction(id: approval.id, hash: approval.hash, scope: choice.scope)) }
                } label: {
                    SettingsOutlinedPillLabel(title: choice.label, compact: true)
                }
                .disabled(model.busy)
                .frame(maxWidth: .infinity, alignment: .trailing)
            }

            HStack(spacing: 8) {
                Spacer(minLength: 8)
                Button {
                    Task { await decide(false) }
                } label: {
                    SettingsOutlinedPillLabel(title: SettingsConnectorText.deny.string(), compact: true)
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

    @ViewBuilder
    private func externalActionDetails(_ action: SettingsConnectorExternalAction) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(action.accountID.isEmpty ? line(.connectorLine, approval.connectorID) : line(.connectorAccount, approval.connectorID, action.accountID))
            if let target = action.target { Text(line(.target, target)) }
            Text(line(.whyHeld, Self.heldReason(action.reason)))
            if let expiresAt = action.expiresAt {
                Text(line(.expires, expiresAt.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: GoatL10n.activeLocale))))
            }
        }
        .font(.caption)
        .foregroundStyle(palette.foregroundMuted.color)
        .fixedSize(horizontal: false, vertical: true)

        if !action.argumentsPreview.isEmpty {
            Text(action.argumentsPreview)
                .font(.caption.monospaced())
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.screen.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .accessibilityLabel(line(.arguments, action.argumentsPreview))
        }
    }

    private func decide(_ approve: Bool) async {
        await model.perform(.decideApproval(id: approval.id, hash: approval.hash, approve: approve))
    }
}
