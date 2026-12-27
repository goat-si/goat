import SwiftUI

// RN: MobileBotChannelsByobParts.tsx:80-241, 250-449.
struct SettingsChannelBindings: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let connection: SettingsBotChannelConnection
    @State private var open = false
    @State private var scope = ""
    @State private var scopeLabel: String?
    @State private var bot = ""
    @State private var botLabel: String?
    @State private var validation: String?
    @State private var showChannelPicker = false
    @State private var showBotPicker = false
    @State private var channelOptions: [SettingsBotChannelScopeOption] = []
    @State private var botOptions: [SettingsBotChannelBotOption] = []
    @State private var channelLoadState: SettingsChannelRoutingLoadState = .idle
    @State private var botLoadState: SettingsChannelRoutingLoadState = .idle

    init(model: SettingsBotChannelsModel, connection: SettingsBotChannelConnection) {
        self.model = model
        self.connection = connection
        _open = State(initialValue: !connection.bindings.isEmpty)
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        let busy = model.isBusy(platform: connection.platform, connectionID: connection.id)
        let saving = model.activeOperation(platform: connection.platform, connectionID: connection.id) == "routing"
        VStack(alignment: .leading, spacing: 10) {
            Button {
                open.toggle()
            } label: {
                HStack {
                    Text(t("Bot bindings (\(connection.bindings.count))"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Text(t(open ? "Hide" : "Manage"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.settingsRowAction)

            if open {
                VStack(alignment: .leading, spacing: 10) {
                    Text(t("Route specific channels or chats to a dedicated GOAT bot."))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)

                    ForEach(connection.bindings, id: \.scopeID) { binding in
                        HStack(alignment: .center, spacing: 8) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(binding.label.map { "\($0) · \(binding.scopeID)" } ?? binding.scopeID)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                Text(botOptions.first(where: { $0.id == binding.botID })?.name ?? binding.botID)
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                if botOptions.contains(where: { $0.id == binding.botID }) {
                                    Text(binding.botID)
                                        .font(.caption.monospaced())
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                            Spacer(minLength: 8)
                            Button {
                                save(connection.bindings.filter { $0.scopeID != binding.scopeID })
                            } label: {
                                SettingsOutlinedPillLabel(title: t("Remove"), compact: true)
                            }
                            .disabled(busy)
                        }
                    }

                    Button {
                        showChannelPicker = true
                        loadChannelOptions()
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: scope.isEmpty ? SettingsChannelRoutingL10n.channelPickerTitle(locale) : (scopeLabel ?? scope),
                            compact: false
                        )
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityLabel(SettingsChannelRoutingL10n.channelPickerTitle(locale))

                    Button {
                        showBotPicker = true
                        loadBotOptions()
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: bot.isEmpty ? SettingsChannelRoutingL10n.botPickerTitle(locale) : (botLabel ?? bot),
                            compact: false
                        )
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityLabel(SettingsChannelRoutingL10n.botPickerTitle(locale))

                    if let validation {
                        Text(t(validation))
                            .font(.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    Button {
                        let scopeID = connection.platform == .slack
                            ? scope.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
                            : scope.trimmingCharacters(in: .whitespacesAndNewlines)
                        let botID = bot.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !scopeID.isEmpty, !botID.isEmpty else {
                            validation = "Enter both a channel/chat ID and a bot ID."
                            return
                        }
                        guard !connection.bindings.contains(where: { $0.scopeID == scopeID }) else {
                            validation = "That channel or chat already has a bot binding."
                            return
                        }
                        save(connection.bindings + [.init(scopeID: scopeID, botID: botID, label: scopeLabel)])
                        scope = ""
                        scopeLabel = nil
                        bot = ""
                        botLabel = nil
                        validation = nil
                    } label: {
                        SettingsPrimaryPillLabel(title: t(saving ? "Saving..." : "Add binding"), compact: true)
                    }
                    .disabled(busy)
                    .opacity(busy ? 0.55 : 1)
                }
                .padding(12)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
        }
        .disabled(busy)
        // Saved bindings name their bot, not only its ID.
        .task(id: open) { if open, !connection.bindings.isEmpty, botLoadState == .idle { loadBotOptions() } }
        .sheet(isPresented: $showChannelPicker) {
            SettingsChannelRoutingPickerSheet(
                kind: .channel,
                channels: channelOptions,
                state: channelLoadState,
                initialID: scope,
                retry: loadChannelOptions,
                onSelect: { id, name in
                    scope = normalizedScopeID(id)
                    scopeLabel = name
                    showChannelPicker = false
                },
                onTypedID: { id in
                    scope = normalizedScopeID(id)
                    scopeLabel = nil
                }
            )
        }
        .sheet(isPresented: $showBotPicker) {
            SettingsChannelRoutingPickerSheet(
                kind: .bot,
                bots: botOptions,
                state: botLoadState,
                initialID: bot,
                retry: loadBotOptions,
                onSelect: { id, name in
                    bot = id
                    botLabel = name
                    showBotPicker = false
                },
                onTypedID: { id in
                    bot = id
                    botLabel = nil
                }
            )
        }
    }

    private func normalizedScopeID(_ value: String) -> String {
        SettingsChannelRoutingSelection.typedID(value, platform: connection.platform) ?? ""
    }

    private func loadChannelOptions() {
        channelLoadState = .loading
        Task {
            do {
                channelOptions = try await model.loadChannelScopes(platform: connection.platform, connectionID: connection.id)
                channelLoadState = .loaded
            } catch {
                channelLoadState = .failed
            }
        }
    }

    private func loadBotOptions() {
        botLoadState = .loading
        Task {
            do {
                botOptions = try await model.loadBotOptions()
                botLoadState = .loaded
            } catch {
                botLoadState = .failed
            }
        }
    }

    private func save(_ bindings: [SettingsBotChannelBinding]) {
        Task { await model.run(.updateRouting(platform: connection.platform, connectionID: connection.id, bindings: bindings)) }
    }
}

struct SettingsChannelCustomBot: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let platform: SettingsBotChannelPlatform
    let connections: [SettingsBotChannelConnection]
    @State private var open = false
    @State private var editingID: String?
    @State private var botToken = ""
    @State private var appToken = ""
    @State private var signingSecret = ""
    @State private var validation: String?

    private var customBots: [SettingsBotChannelConnection] {
        connections.filter { $0.mode == "byob" }
    }

    private var botTokenPlaceholder: String {
        switch platform {
        case .slack: "xoxb-..."
        case .telegram: "123456789:ABCdef..."
        case .discord: "Discord bot token"
        }
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        let configuring = model.isConfiguring(platform)
        VStack(alignment: .leading, spacing: 10) {
            Button {
                open.toggle()
            } label: {
                HStack(alignment: .center, spacing: 8) {
                    Text(t(customBots.isEmpty ? "Add custom bot (BYOB)" : "Custom BYOB bots (\(customBots.count))"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Spacer(minLength: 8)
                    Text(t(open ? "Hide" : "Configure"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if open {
                VStack(alignment: .leading, spacing: 10) {
                    if platform == .telegram {
                        Text(t("Supports @BotFather tokens and Telegram Bot API 9.6 Managed Bots (getManagedBotToken)."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    if !customBots.isEmpty {
                        Text(t(editingID == nil ? "Adding another custom bot" : "Updating existing BYOB bot"))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                            Button {
                                editingID = nil
                            } label: {
                                SettingsOutlinedPillLabel(title: t("Add another bot"), selected: editingID == nil, compact: true)
                            }
                            .buttonStyle(.plain)

                            ForEach(customBots) { bot in
                                Button {
                                    editingID = bot.id
                                } label: {
                                    SettingsOutlinedPillLabel(title: bot.name, selected: editingID == bot.id, compact: true)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    // RN Slack BYOB field order: App token (xapp-) FIRST, Bot token (xoxb-) SECOND, Signing secret THIRD.
                    if platform == .slack {
                        SecureField(t("xapp-1-..."), text: $appToken)
                            .settingsBorderedInput()
                    }
                    SecureField(t(botTokenPlaceholder), text: $botToken)
                        .settingsBorderedInput()
                    if platform == .slack {
                        SecureField(t("Signing secret (optional)"), text: $signingSecret)
                            .settingsBorderedInput()
                    }

                    if let validation {
                        Text(t(validation))
                            .font(.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    Button {
                        let bot = botToken.trimmingCharacters(in: .whitespacesAndNewlines)
                        let app = appToken.trimmingCharacters(in: .whitespacesAndNewlines)
                        let signing = signingSecret.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !bot.isEmpty else {
                            validation = "Paste a bot token to continue."
                            return
                        }
                        guard platform != .slack || !app.isEmpty else {
                            validation = "Slack BYOB requires both an App token (xapp-) and Bot token (xoxb-)."
                            return
                        }
                        Task {
                            let saved = await model.run(.configureByob(
                                platform: platform,
                                connectionID: editingID,
                                botToken: bot,
                                appToken: app.isEmpty ? nil : app,
                                signingSecret: signing.isEmpty ? nil : signing
                            ))
                            if saved {
                                botToken = ""
                                appToken = ""
                                signingSecret = ""
                                editingID = nil
                                validation = nil
                            }
                        }
                    } label: {
                        SettingsPrimaryPillLabel(
                            title: t(SettingsChannelPresentation.customBotSaveLabel(editing: editingID != nil, saving: configuring)),
                            compact: true
                        )
                    }
                    .buttonStyle(.plain)
                    .disabled(configuring)
                    .opacity(configuring ? 0.55 : 1)
                }
            }
        }
        .disabled(configuring)
    }
}
