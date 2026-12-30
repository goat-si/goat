import SwiftUI

/// SettingsGoatBotRouteScreen.tsx:76-217.
struct SettingsBotHomePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotHomeModel
    let preferences: SettingsPreferences

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        List {
            if let error = model.error {
                Section {
                    Text(SettingsBotSentence.text(error, locale: effectiveLocale))
                    Button(GoatL10n.string(.actionRetry, locale: effectiveLocale)) { Task { await model.refresh() } }
                }
            }
            if let snapshot = model.snapshot {
                if snapshot.supported {
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id }), let profile = model.profile {
                        SettingsBotProfileHost(makeModel: { profile(id) }).id("profile:\(id)")
                    }
                    Section {
                        Text(GoatL10n.sourceText("The computer where GOAT Bot answers and receives work.", locale: effectiveLocale))
                        Text(model.busy ? GoatL10n.sourceText("Saving…", locale: effectiveLocale) : model.homeStatusText(locale: effectiveLocale))
                    }
                    if let alerts = model.alerts { SettingsBotAlertsSection(model: alerts) }
                    Section(GoatL10n.sourceText("Computers", locale: effectiveLocale)) {
                        ForEach(model.targets) { target in
                            Button { Task { await model.selectHome(target.id) } } label: {
                                HStack {
                                    Label(target.label, systemImage: "desktopcomputer")
                                    Spacer()
                                    if target.id == snapshot.homeID { Text(GoatL10n.sourceText("Current home", locale: effectiveLocale)) }
                                    else if !target.connected { Text(GoatL10n.string(.commonOffline, locale: effectiveLocale)) }
                                    else if !target.writable { Text(GoatL10n.sourceText("Permission required", locale: effectiveLocale)) }
                                }
                            }.disabled(!model.canSelectHome(target.id))
                        }
                    }
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id }), let models = model.models {
                        SettingsBotModelsHost(makeModel: { models(id) }).id("models:\(id)")
                    }
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id && $0.connected }), let tools = model.tools {
                        SettingsBotToolsHost(makeModel: { tools(id) }).id("tools:\(id)")
                    }
                    if snapshot.resolutionKnown, let id = snapshot.homeID,
                       snapshot.targets.contains(where: { $0.id == id && $0.connected }), let api = model.api {
                        SettingsBotApiHost(makeModel: { api(id) }).id("api:\(id)")
                    }
                } else {
                    let alternatives = SettingsBotHomeModel.offlineSwitchTargets(snapshot)
                    if alternatives.isEmpty {
                        Text(snapshot.targets.isEmpty
                            ? GoatL10n.sourceText("Pair a machine to choose where GOAT Bot runs.", locale: effectiveLocale)
                            : GoatL10n.sourceText("Update GOAT on your computer to choose where GOAT Bot runs.", locale: effectiveLocale))
                    } else {
                        Section(GoatL10n.sourceText("Switch computer", locale: effectiveLocale)) {
                            Text(GoatL10n.sourceText("The current computer is offline. Choose where this device's GOAT Bot should answer.", locale: effectiveLocale))
                            ForEach(alternatives) { target in
                                Button(target.label) {
                                    preferences.switchGoatBotComputer(to: target.id, homeSupported: snapshot.supported)
                                    Task { await model.refresh() }
                                }
                            }
                        }
                    }
                }
                if let id = snapshot.resolvedProactiveTargetID, let proactive = model.proactive {
                    SettingsBotProactiveHost(makeModel: { proactive(id) }).id("proactive:\(id)")
                }
            } else if model.error == nil { ProgressView() }
            Section(GoatL10n.sourceText("Visibility", locale: effectiveLocale)) {
                Toggle(GoatL10n.sourceText("Show GOAT Bot threads", locale: effectiveLocale), isOn: Binding(
                    get: { preferences.document.resolvedShowGoatBotThreads },
                    set: { value in preferences.update { $0.showGoatBotThreads = value } }
                ))
                Text(GoatL10n.sourceText("List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.", locale: effectiveLocale))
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
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @State private var authorization = SettingsChannelAuthorization()
    @Bindable var model: SettingsBotChannelsModel
    var callbackScheme: String = "goat2"

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let notice = model.notice {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(t(notice))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        if model.canRetry {
                            Button {
                                Task { await model.refresh() }
                            } label: {
                                SettingsOutlinedPillLabel(title: t("Try again"))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }

                if case let .legacySlack(state) = model.snapshot {
                    SettingsLegacySlackSections(model: model, state: state)
                }

                if case let .available(computer, connections) = model.snapshot {
                    hostHeader(computer: computer, connections: connections)
                    SettingsChannelPlatformPills(platforms: model.platforms, selection: model.filter) { model.filter = $0 }
                    ForEach(model.platforms.filter { model.filter == nil || model.filter == $0 }, id: \.self) { platform in
                        platformCard(
                            platform: platform,
                            computer: computer,
                            connections: connections.filter { $0.platform == platform }
                        )
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 32)
        }
        .background(palette.sheet.color)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(t("Channels"))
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
        // Starts over whenever the list begins or stops waiting on something (offline, connecting, reconnecting).
        .task(id: model.recheckInterval) { await model.followStatus() }
    }

    private func hostHeader(computer: String, connections: [SettingsBotChannelConnection]) -> some View {
        let connectedCount = connections.filter { $0.status == "connected" }.count
        return HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(computer)
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Text(t(connectedCount == 1 ? "1 connected channel" : "\(connectedCount) connected channels"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Spacer(minLength: 8)
            Button {
                Task { await model.refresh() }
            } label: {
                SettingsOutlinedPillLabel(title: t("Refresh"))
            }
            .buttonStyle(.plain)
            .disabled(model.loading)
        }
    }

    private func platformCard(
        platform: SettingsBotChannelPlatform,
        computer: String,
        connections: [SettingsBotChannelConnection]
    ) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                if let glyph = GoatChannelKind(rawValue: platform.rawValue) {
                    GoatChannelGlyph(channel: glyph, size: 20, renderingMode: .brand)
                        .padding(.top, 2)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(platform.label)
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    Text(t(SettingsChannelPresentation.subtitle(platform)))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            if platform == .discord {
                Text(t("From your GOAT conversations, the bot can list channels, look up members, read channels and threads, and send messages. Member lists need Server Members Intent; message text needs Message Content Intent (Developer Portal > Bot > Privileged Gateway Intents). People writing in Discord cannot use these tools."))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if model.canConnect(platform) {
                SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                    Button {
                        Task { await model.connect(platform) }
                    } label: {
                        SettingsPrimaryPillLabel(
                            title: t(model.connectButtonTitle(platform, count: connections.count)))
                    }
                    .buttonStyle(.plain)
                    .disabled(model.isConnecting(platform))
                    .opacity(model.isConnecting(platform) ? 0.6 : 1)

                    if model.shouldRefreshAfterConnect(platform) {
                        Button {
                            Task { await model.refresh() }
                        } label: {
                            SettingsOutlinedPillLabel(title: t("Refresh"))
                        }
                        .buttonStyle(.plain)
                    }
                }
            } else {
                Text(t("Sign-in is not available for this app build. Use the production app or configure a custom bot."))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let error = model.connectFailure(platform) {
                Text(t(error))
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let feedback = model.connectFeedback(platform) {
                Text(t(feedback))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            ForEach(connections) { connection in
                SettingsChannelConnectionRow(model: model, platform: platform, connection: connection)
            }

            SettingsChannelCustomBot(model: model, platform: platform, connections: connections)

            if let error = model.configurationFailure(platform) {
                Text(t(error))
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let feedback = model.configurationFeedback(platform) {
                Text(t(feedback))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Text(t("Disconnect and Remove stay in the GOAT desktop app on \(computer): Settings › Channels."))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .settingsPanelCard(palette)
    }
}

/// SettingsConnectorsRouteScreen.tsx:498-613.
struct SettingsBotConnectorsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel
    @State private var showsConnectApps = false
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                ConnectAppsEntryRow(showsDot: model.connectApps.showsReauthDot) { showsConnectApps = true }
                SettingsConnectorComputerSection(model: model)
                if let notice = model.signIn.notice { ConnectAppsNoticeCard(model: model, notice: notice) }
                if let error = model.error {
                    if model.showsLoadedContent {
                        Text(error)
                            .font(.footnote)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                            .settingsPanelCard(palette, radius: 12, padding: 12)
                    } else {
                        VStack(alignment: .leading, spacing: 12) {
                            Text(error)
                                .font(.subheadline)
                                .foregroundStyle(palette.danger.color)
                                .fixedSize(horizontal: false, vertical: true)
                            Button {
                                Task { await model.refresh() }
                            } label: {
                                SettingsOutlinedPillLabel(title: ConnectAppsText.actionRetry.string(language))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                if let snapshot = model.snapshot {
                    switch snapshot {
                    case .noComputer:
                        Text(ConnectAppsText.noComputerBody.string(language))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    case let .available(connectors):
                        SettingsConnectorDetails(model: model, connectors: connectors, bots: [], grants: [], approvals: [], builtIns: [])
                    case let .detailed(connectors, bots, grants, approvals, builtIns, _):
                        SettingsConnectorDetails(model: model, connectors: connectors, bots: bots, grants: grants, approvals: approvals, builtIns: builtIns)
                    }
                } else if model.error == nil {
                    Text(ConnectAppsText.loading.string(language))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 32)
        }
        .background(palette.sheet.color)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(GoatL10n.string(forKey: "settings_connectors", defaultValue: "Connectors", locale: language))
        .tint(palette.primary.color)
        .connectorSignInSheets(model, isActive: !showsConnectApps) { model.openSettingsPage(.settingsGoatBot) }
        .connectAppsSheet(isPresented: $showsConnectApps, model: model) { name in
            // This is that page already.
            if name != .settingsConnectors { model.openSettingsPage(name) }
        }
        .task {
            await model.refresh()
        }
    }
}
