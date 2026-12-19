import SwiftUI

/// SettingsGoatBotRouteScreen.tsx:76-217.
struct SettingsBotHomePage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotHomeModel
    let preferences: SettingsPreferences
    var body: some View {
        List {
            if let error = model.error { Section { Text(error); Button("Try again") { Task { await model.refresh() } } } }
            if let snapshot = model.snapshot {
                if snapshot.supported {
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id }), let profile = model.profile {
                        SettingsBotProfileHost(makeModel: { profile(id) }).id(id)
                    }
                    Section {
                        Text("The computer where GOAT Bot answers and receives work.")
                        Text(model.busy ? "Saving…" : model.homeStatus)
                    }
                    if let alerts = model.alerts { SettingsBotAlertsSection(model: alerts) }
                    Section("Computers") {
                        ForEach(model.targets) { target in
                            Button { Task { await model.selectHome(target.id) } } label: {
                                HStack {
                                    Label(target.label, systemImage: "desktopcomputer")
                                    Spacer()
                                    if target.id == snapshot.homeID { Text("Current home") }
                                    else if !target.connected { Text("Offline") }
                                    else if !target.writable { Text("Permission required") }
                                }
                            }.disabled(!model.canSelectHome(target.id))
                        }
                    }
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id }), let models = model.models {
                        SettingsBotModelsHost(makeModel: { models(id) }).id(id)
                    }
                } else {
                    Text(snapshot.targets.isEmpty ? "Pair a machine to choose where GOAT Bot runs." : "Update GOAT on your computer to choose where GOAT Bot runs.")
                }
                if let id = snapshot.resolvedProactiveTargetID, let proactive = model.proactive {
                    SettingsBotProactiveHost(makeModel: { proactive(id) }).id(id)
                }
            } else if model.error == nil { ProgressView() }
            Section("Visibility") {
                Toggle("Show GOAT Bot threads", isOn: Binding(
                    get: { preferences.document.resolvedShowGoatBotThreads },
                    set: { value in preferences.update { $0.showGoatBotThreads = value } }
                ))
                Text("List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.")
                    .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle("GOAT Bot")
        // Neutral ink for buttons and switches, as the other Settings pages (RN ThemedSwitch, mobileTheme.ts:447).
        .tint(palette.primary.color)
        .task { await model.refresh() }
    }
}

/// SettingsChannelsRouteScreen.tsx:76-195.
struct SettingsBotChannelsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @State private var authorization = SettingsChannelAuthorization()
    @Bindable var model: SettingsBotChannelsModel
    var callbackScheme: String = "goat2"
    var body: some View {
        List {
            if let notice = model.notice {
                Section { Text(notice); if model.canRetry { Button("Try again") { Task { await model.refresh() } } } }
            }
            if case let .legacySlack(state) = model.snapshot {
                SettingsLegacySlackSections(model: model, state: state)
            }
            if case let .available(computer, connections) = model.snapshot {
                Section {
                    Text(computer)
                    Text(connections.filter { $0.status == "connected" }.count == 1 ? "1 connected channel" : "\(connections.filter { $0.status == "connected" }.count) connected channels")
                    Button("Refresh") { Task { await model.refresh() } }
                    Picker("Platform", selection: $model.filter) {
                        Text("All").tag(Optional<SettingsBotChannelPlatform>.none)
                        ForEach(model.platforms, id: \.self) { Text($0.label).tag(Optional($0)) }
                    }
                }
                ForEach(model.platforms.filter { model.filter == nil || model.filter == $0 }, id: \.self) { platform in
                    Section(platform.label) {
                        HStack {
                            if let glyph = GoatChannelKind(rawValue: platform.rawValue) { GoatChannelGlyph(channel: glyph, size: 20) }
                            Text(SettingsChannelPresentation.subtitle(platform)).font(.footnote)
                        }
                        if platform == .discord {
                            Text("From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools.").font(.footnote)
                        }
                        if model.canConnect(platform) {
                            Button(SettingsChannelPresentation.connectLabel(platform, count: connections.filter { $0.platform == platform }.count)) { Task { await model.connect(platform) } }.disabled(model.isConnecting(platform))
                        } else {
                            Text("Sign-in is not available for this app build. Use the production app or configure a custom bot.").font(.footnote)
                        }
                        if model.shouldRefreshAfterConnect(platform) {
                            Button("Refresh") { Task { await model.refresh() } }
                        }
                        if let error = model.connectFailure(platform) { Text(error) }
                        if let feedback = model.connectFeedback(platform) { Text(feedback) }
                        ForEach(connections.filter { $0.platform == platform }) { connection in
                            VStack(alignment: .leading) {
                                HStack { Text(connection.name); Spacer(); Text(connection.status == "disabled" ? "Off" : connection.status.capitalized) }
                                if let scope = connection.externalScopeID { Text(scope).font(.footnote) }
                                if let mode = connection.mode { Text(mode == "oauthManaged" ? "1-Click OAuth" : "BYOB") }
                                if let authMode = connection.authMode {
                                    Text(SettingsChannelPresentation.access(authMode: authMode, runtimeMode: connection.runtimeMode))
                                }
                                if let note = SettingsChannelPresentation.attachmentDescription(connection) { Text(note).font(.footnote) }
                                if let error = connection.lastError, !error.isEmpty { Text(SettingsChannelPresentation.errorDescription(error)) }
                                if let warning = connection.remoteRevokeWarning, !warning.isEmpty { Text(SettingsChannelPresentation.redact(warning)) }
                                if connection.platform == .slack { SettingsSlackScopeNotice(report: connection.scopeReport) }
                                Button("Test ping") { Task { await model.run(.testPing(platform: platform, connectionID: connection.id)) } }
                                    .disabled(model.isBusy(platform: platform, connectionID: connection.id))
                                Button("Reconnect") { Task { await model.run(.reconnect(platform: platform, connectionID: connection.id)) } }
                                    .disabled(model.isBusy(platform: platform, connectionID: connection.id))
                                Button("Make link code") { Task { await model.run(.issueLinkCode(platform: platform, connectionID: connection.id)) } }
                                    .disabled(model.isBusy(platform: platform, connectionID: connection.id))
                                if let code = model.linkCode(platform: platform, connectionID: connection.id) {
                                    SettingsChannelLink(code: code.code, expiresAt: code.expiresAt, url: code.deepLinkURL, platform: platform, mode: connection.mode ?? "")
                                }
                                Text("\(connection.linkedUsers.count) linked accounts").font(.footnote)
                                ForEach(connection.linkedUsers) { user in
                                    HStack {
                                        VStack(alignment: .leading) {
                                            Text(user.displayName ?? user.id)
                                            Text("GOAT account \(user.goatAccountID)").font(.footnote)
                                        }
                                        Spacer()
                                        Button("Unlink") { Task { await model.run(.unlinkUser(platform: platform, connectionID: connection.id, externalUserID: user.id)) } }
                                            .disabled(model.isBusy(platform: platform, connectionID: connection.id))
                                    }
                                }
                                if let error = model.actionFailure(platform: platform, connectionID: connection.id) { Text(error) }
                                if let feedback = model.feedback(platform: platform, connectionID: connection.id) { Text(feedback) }
                                SettingsChannelBindings(model: model, connection: connection)
                            }
                        }
                        SettingsChannelCustomBot(model: model, platform: platform, connections: connections.filter { $0.platform == platform })
                        if let error = model.configurationFailure(platform) { Text(error) }
                        if let feedback = model.configurationFeedback(platform) { Text(feedback) }
                        Text("Disconnect and Remove stay in the GOAT desktop app on \(computer): Settings › Channels.").font(.footnote)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle("Channels")
        // Neutral ink for buttons and switches, as the other Settings pages (RN ThemedSwitch, mobileTheme.ts:447).
        .tint(palette.primary.color)
        .task {
            model.setAuthorizationHandlers(authorize: { try await authorization.authorize($0, callbackScheme: callbackScheme) }, openTelegram: { url in
                let accepted = await withCheckedContinuation { continuation in
                    openURL(url) { continuation.resume(returning: $0) }
                }
                if !accepted { throw GoatCoreError.rpcFailure(message: "Could not open Telegram") }
            })
            await model.refresh()
        }
    }
}

/// SettingsConnectorsRouteScreen.tsx:498-613.
struct SettingsBotConnectorsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @Bindable var model: SettingsBotConnectorsModel
    var body: some View {
        List {
            if let error = model.error {
                Section {
                    Text(error)
                    if !model.showsLoadedContent { Button("Try again") { Task { await model.refresh() } } }
                }
            }
            if let snapshot = model.snapshot {
                switch snapshot {
                case .noComputer:
                    Text("Pair a computer to manage personal connectors, OAuth sign-in, and standing grants.")
                case let .available(connectors):
                    SettingsConnectorDetails(model: model, connectors: connectors, bots: [], grants: [], approvals: [], builtIns: [])
                case let .detailed(connectors, bots, grants, approvals, builtIns):
                    SettingsConnectorDetails(model: model, connectors: connectors, bots: bots, grants: grants, approvals: approvals, builtIns: builtIns)
                }
            } else if model.error == nil { ProgressView() }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle("Connectors")
        // Neutral ink for buttons and switches, as the other Settings pages (RN ThemedSwitch, mobileTheme.ts:447).
        .tint(palette.primary.color)
        .onOpenURL { url in Task { await model.handleOAuthReturn(url) } }
        .task {
            model.setOpenURL { url in
                let accepted = await withCheckedContinuation { continuation in
                    openURL(url) { continuation.resume(returning: $0) }
                }
                if !accepted { throw GoatCoreError.rpcFailure(message: "Could not open browser") }
            }
            await model.refresh()
        }
    }
}
