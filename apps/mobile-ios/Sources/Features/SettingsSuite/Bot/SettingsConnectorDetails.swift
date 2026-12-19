import SwiftUI

// RN: SettingsConnectorsRouteScreen.tsx:94-448, 498-690.
struct SettingsConnectorDetails: View {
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
    private var selectedBot: SettingsConnectorBot? { bots.first { $0.id == selectedBotID } ?? bots.first }
    var body: some View {
        if bots.count > 1 {
            Section("Bot connector scope") {
                Picker("Bot", selection: $selectedBotID) {
                    ForEach(bots) { bot in Text(bot.name).tag(Optional(bot.id)) }
                }
            }.onAppear { if selectedBotID == nil { selectedBotID = bots.first?.id } }
        }
        if !approvals.isEmpty {
            Section("Pending owner approvals") {
                ForEach(approvals) { approval in
                    SettingsConnectorApprovalRow(model: model, approval: approval)
                }
            }
        }
        Section("Installed connectors (\(connectors.count))") {
            Button("Refresh") { Task { await model.refresh() } }.disabled(model.busy)
            if connectors.isEmpty { Text("No connectors installed on this computer yet. Add official MCP or Google Workspace connectors from GOAT Desktop.") }
            ForEach(connectors) { connector in
                SettingsConnectorItem(model: model, connector: connector, bot: selectedBot)
            }
        }
        if !builtIns.isEmpty {
            Section("Built-in integrations") {
                ForEach(builtIns) { item in
                    HStack {
                        SettingsConnectorBrandChip(id: item.platform)
                        VStack(alignment: .leading) {
                            Text(item.displayName)
                            Text("Built-in · " + (item.connected ? "Connected" : "Not connected")).font(.footnote)
                        }
                        Spacer()
                        if model.canOpenBuiltIn(platform: item.platform) {
                            Button(item.platform == "github" ? "Open Source Control" : "Open Channels") {
                                model.openBuiltIn(platform: item.platform)
                            }
                        }
                    }
                    // The button shares the row with the label: only the button opens the page.
                    .buttonStyle(.settingsRowAction)
                }
            }
        }
        if !grants.isEmpty {
            Section("Standing grants") {
                ForEach(grants) { grant in
                    HStack {
                        SettingsConnectorBrandChip(id: grant.connectorID, small: true)
                        VStack(alignment: .leading) {
                            Text("\(grant.connectorID) · \(grant.action)")
                            Text("\(grant.accountID) → \(grant.recipientOrTarget)").font(.footnote)
                        }
                        Spacer()
                        Button("Revoke") { Task { await model.perform(.revokeGrant(id: grant.id)) } }.disabled(model.busy)
                    }
                    // A tap on the grant text must not revoke it.
                    .buttonStyle(.settingsRowAction)
                }
            }
        }
        Section("Manual OAuth callback fallback") {
            Button(showCallback ? "Hide" : "Open") { showCallback.toggle() }
            if showCallback {
                TextField("OAuth state", text: $callbackState)
                TextField("Authorization code", text: $callbackCode)
                Button("Complete sign-in") {
                    Task {
                        let saved = await model.perform(.completeOAuth(state: callbackState.trimmingCharacters(in: .whitespacesAndNewlines), code: callbackCode.trimmingCharacters(in: .whitespacesAndNewlines)))
                        if saved { callbackState = ""; callbackCode = ""; showCallback = false }
                    }
                }.disabled(model.busy || callbackState.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || callbackCode.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }
}

struct SettingsConnectorItem: View {
    @Bindable var model: SettingsBotConnectorsModel
    let connector: SettingsBotConnector
    let bot: SettingsConnectorBot?
    @State private var showSecret = false
    @State private var slotName = "oauth_client_id"
    @State private var secret = ""
    @State private var saved = false
    private var pending: Bool { connector.onboardingState == "pending_approval" }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack { SettingsConnectorBrandChip(id: connector.id, preset: connector.catalogPresetID); Text(connector.displayName); Spacer(); Text(status) }
            if let detail = connector.healthDetail { Text(detail).font(.footnote) }
            if connector.onboardingState == "needs_reconsent" {
                Button("Approve") { Task { await model.perform(.reconsent(id: connector.id, expectedSurfaceHash: connector.surfaceHash ?? "")) } }.disabled(model.busy)
            }
            if connector.oauthSupported {
                if model.canStartOAuth {
                    Button(connector.onboardingState == "connected" ? "Re-authenticate" : "Sign in") {
                        Task { await model.perform(.startOAuth(server: connector.id, mobileScheme: model.callbackScheme)) }
                    }.disabled(model.busy || pending)
                } else {
                    Text("Sign-in is not available for this app build. Use the production app or the manual callback below.").font(.footnote)
                }
                if connector.onboardingState == "connected" {
                    Button("Sign out") { Task { await model.perform(.revokeOAuth(server: connector.id)) } }.disabled(model.busy || pending)
                }
            }
            Button(connector.enabled ? "Disable" : "Enable") { Task { await model.toggle(connector) } }.disabled(model.busy || pending)
            if let bot {
                Picker("\(bot.name) access", selection: Binding(
                    get: { bot.connectorAccess[connector.id] ?? bot.defaultAccess },
                    set: { value in Task { await model.perform(.setBotAccess(botID: bot.id, connectorID: connector.id, access: value)) } }
                )) {
                    Text("Off").tag(SettingsConnectorAccess.off)
                    Text("Read").tag(SettingsConnectorAccess.readOnly)
                    Text("Read & Write").tag(SettingsConnectorAccess.readWrite)
                }.disabled(model.busy)
            }
            Button(showSecret ? "Hide secret" : "Set secret") { showSecret.toggle() }.disabled(model.busy)
            if showSecret {
                Text("Write-only vault secret (never shown again)").font(.footnote)
                TextField("Secret slot name", text: $slotName)
                SecureField("Enter secret value", text: Binding(get: { secret }, set: { secret = $0; saved = false }))
                if saved { Text("Stored securely.").font(.footnote) }
                Button("Save secret") {
                    Task {
                        let stored = await model.perform(.saveSecret(connectorID: connector.id, slotName: slotName.trimmingCharacters(in: .whitespacesAndNewlines), value: secret.trimmingCharacters(in: .whitespacesAndNewlines)))
                        if stored { secret = ""; saved = true }
                    }
                }.disabled(model.busy || secret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        // One List row holds several actions. A default-styled button makes the whole row its hit area,
        // so one tap would run every action in the row (pass-10 P10T2-07).
        .buttonStyle(.settingsRowAction)
    }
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
}

struct SettingsConnectorApprovalRow: View {
    @Bindable var model: SettingsBotConnectorsModel
    let approval: SettingsConnectorApproval
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            switch approval.details {
            case let .install(name, serverURL, command, arguments, domains, scopes, read, write, send):
                Text("Approve install: \(name)").font(.headline)
                Text("Human approval required")
                if let serverURL { Text(serverURL) }
                if let command { Text("Command: \(([command] + arguments).joined(separator: " "))") }
                Text("Domains: \(domains.isEmpty ? "None" : domains.joined(separator: ", "))")
                if !scopes.isEmpty { Text("Scopes: \(scopes.joined(separator: ", "))") }
                Text("Tools: \(read.count) read, \(write.count) write, \(send.count) external send")
            case let .draft(from, to, cc, bcc, subject, body, attachments):
                Text("Email Draft-to-Send approval").font(.headline)
                Text("Enforced even at Full Access")
                Text("From: \(from)")
                Text("To: \(to.joined(separator: ", "))")
                if !cc.isEmpty { Text("Cc: \(cc.joined(separator: ", "))") }
                if !bcc.isEmpty { Text("Bcc: \(bcc.joined(separator: ", "))") }
                if !attachments.isEmpty { Text("Attachments: \(attachments.joined(separator: ", "))") }
                Text(subject)
                Text(body)
            }
            if let origin = approval.origin { Text(origin.displayText).font(.footnote) }
            HStack {
                Button("Deny") { Task { await decide(false) } }
                Button(approveLabel) { Task { await decide(true) } }
            }.disabled(model.busy)
        }
        // Deny and Approve share one List row: each keeps its own hit area (pass-10 P10T2-07).
        .buttonStyle(.settingsRowAction)
    }
    private var approveLabel: String {
        if case .draft = approval.details { return "Approve & send" }
        return "Approve & install"
    }
    private func decide(_ approve: Bool) async {
        await model.perform(.decideApproval(id: approval.id, hash: approval.hash, approve: approve))
    }
}
