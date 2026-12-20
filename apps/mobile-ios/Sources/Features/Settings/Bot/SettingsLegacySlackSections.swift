import SwiftUI

// RN: SettingsChannelsRouteScreen.tsx:198-298; MobileSlackToolOptIns.tsx:49-155.
struct SettingsLegacySlackSections: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotChannelsModel
    let state: SettingsBotLegacySlackState

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    GoatChannelGlyph(channel: .slack, size: 20, renderingMode: .brand)
                    Text("Slack")
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                }

                switch state {
                case let .ready(computer, config):
                    if let config, config.hasAppToken, config.hasBotToken {
                        let statusLabel = config.status == "disabled" ? "Off" : config.status.capitalized
                        let activeOp = model.activeLegacyOperation(connectionID: config.connectionID)
                        HStack {
                            Text(computer)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            SettingsBadgePill(
                                text: statusLabel,
                                tone: config.status == "connected" ? .success : (config.status == "error" ? .danger : .neutral)
                            )
                        }
                        Text(SettingsChannelPresentation.access(authMode: config.authMode, runtimeMode: config.runtimeMode))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        if let teamID = config.teamID {
                            Text("Workspace \(teamID)")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        if let botUserID = config.botUserID {
                            Text("Bot \(botUserID)")
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        SettingsSlackScopeNotice(report: config.scopeReport)
                        if let error = config.lastError, !error.isEmpty {
                            Text(SettingsChannelPresentation.slackError(error))
                                .font(.caption)
                                .foregroundStyle(palette.danger.color)
                        }
                        SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                            Button {
                                Task { await model.run(.legacyTestPing(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: activeOp == "ping" ? "Testing..." : "Test ping", compact: true)
                            }
                            .disabled(model.busy)

                            Button {
                                Task { await model.run(.legacyReconnect(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: activeOp == "reconnect" ? "Reconnecting..." : "Reconnect", compact: true)
                            }
                            .disabled(model.busy)

                            Button {
                                Task { await model.run(.legacyIssueLinkCode(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: activeOp == "link" ? "Generating..." : "Generate link code", compact: true)
                            }
                            .disabled(model.busy)
                        }
                        if let code = model.linkCode(platform: .slack, connectionID: config.connectionID) {
                            SettingsChannelLink(code: code.code, expiresAt: code.expiresAt, url: code.deepLinkURL, platform: .slack, mode: "byob")
                        }
                        Text("To change the tokens or disconnect Slack, open the GOAT desktop app on \(computer): Settings › Channels › Slack.")
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text("\(computer): Not set up")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text("Slack tokens are entered in the GOAT desktop app on \(computer): Settings › Channels › Slack. Once Slack is connected, its status, Test ping, Reconnect and link codes work here on the phone.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                case let .desktopOnly(computer):
                    Text("\(computer): Set up in the desktop app")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .unsupported(computer):
                    Text("\(computer): Not available on this computer")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .checking(computer):
                    Text("\(computer): Checking...")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .error(computer, _):
                    Text("\(computer): Couldn't read Slack settings")
                        .font(.subheadline)
                        .foregroundStyle(palette.danger.color)
                    Button {
                        Task { await model.refresh() }
                    } label: {
                        SettingsOutlinedPillLabel(title: "Try again", compact: true)
                    }
                }

                if let error = model.actionError {
                    Text(error).font(.caption).foregroundStyle(palette.danger.color)
                }
                if let feedback = model.actionFeedback {
                    Text(feedback).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .settingsPanelCard(palette)
            .buttonStyle(.settingsRowAction)

            if case let .ready(_, config?) = state, config.hasAppToken, config.hasBotToken, !config.linkedUsers.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Linked accounts")
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    Text(SettingsChannelPresentation.linkedAccounts(config.linkedUsers.count))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    ForEach(config.linkedUsers) { user in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(user.id)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                Text("GOAT account \(user.goatAccountID)")
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            Spacer()
                            Button {
                                Task { await model.run(.legacyUnlinkUser(connectionID: config.connectionID, slackUserID: user.id)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: "Unlink", compact: true)
                            }
                            .disabled(model.busy)
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                }
                .settingsPanelCard(palette)
            }

            if case let .ready(_, config?) = state, config.hasAppToken, config.hasBotToken {
                SettingsSlackToolSection(model: model, config: config).id(config.toolOptIns)
            }

            switch state {
            case .desktopOnly, .ready(_, nil):
                SettingsSlackManifestSection(options: .init(members: false, history: false, search: false, historyChannelIDs: []))
            case let .ready(_, config?) where !config.hasAppToken || !config.hasBotToken:
                SettingsSlackManifestSection(options: config.toolOptIns)
            default:
                EmptyView()
            }
        }
    }
}

private struct SettingsSlackToolSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsBotChannelsModel
    let config: SettingsLegacySlackConfiguration
    @State private var draft: SettingsSlackToolOptIns
    @State private var channel = ""
    @State private var validation: String?
    @State private var showManifest = false

    init(model: SettingsBotChannelsModel, config: SettingsLegacySlackConfiguration) {
        self.model = model
        self.config = config
        _draft = State(initialValue: config.toolOptIns)
    }

    var body: some View {
        let saving = model.activeLegacyOperation(connectionID: config.connectionID) == "tools"
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 12) {
                Text("Agent tools")
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Text("These switches apply to people writing to the bot in Slack. Your GOAT conversations can use these tools; search still needs its opt-in and your user token.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Toggle("Member lookup", isOn: $draft.members).tint(palette.primary.color)
                Text("Let people in Slack look up members.").font(.caption).foregroundStyle(palette.foregroundMuted.color)
                Toggle("Channel history", isOn: $draft.history).tint(palette.primary.color)
                Text("Let people in Slack read the channels you allow.").font(.caption).foregroundStyle(palette.foregroundMuted.color)
                if draft.history {
                    if draft.historyChannelIDs.isEmpty {
                        Text("Add at least one channel. History stays off until a channel is allowed.")
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    ForEach(draft.historyChannelIDs, id: \.self) { id in
                        HStack {
                            Text(id).font(.caption.monospaced())
                            Spacer()
                            Button {
                                draft.historyChannelIDs.removeAll { $0 == id }
                            } label: {
                                SettingsOutlinedPillLabel(title: "Remove", compact: true)
                            }
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                    HStack(spacing: 8) {
                        TextField("Channel ID", text: $channel)
                            .settingsBorderedInput()
                        Button {
                            let id = channel.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
                            guard SettingsSlackManifest.isValidChannelID(id) else {
                                validation = "Use a Slack channel ID that starts with C or G."
                                return
                            }
                            if !draft.historyChannelIDs.contains(id) { draft.historyChannelIDs.append(id) }
                            channel = ""
                            validation = nil
                        } label: {
                            SettingsOutlinedPillLabel(title: "Add", compact: true)
                        }
                        .disabled(channel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                    .buttonStyle(.settingsRowAction)
                }
                if let validation {
                    Text(validation).font(.caption).foregroundStyle(palette.danger.color)
                }
                Toggle("Search", isOn: $draft.search).tint(palette.primary.color)
                Text("Allow Slack search. This switch and your user token are required in your GOAT conversations too.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if draft.search {
                    Text(config.hasUserToken == true ? "A user token is saved on the computer." : "Search needs a user token. Add it in the GOAT desktop app: Settings › Channels › Slack.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Text("New permissions work after you add them to your Slack app and reinstall it. The manifest includes the tools turned on above.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                    Button {
                        Task { await model.run(.legacySetToolOptIns(connectionID: config.connectionID, toolOptIns: draft)) }
                    } label: {
                        SettingsPrimaryPillLabel(title: saving ? "Saving..." : "Save tools", compact: true)
                    }
                    .disabled(model.busy || draft == config.toolOptIns)
                    .opacity(model.busy || draft == config.toolOptIns ? 0.5 : 1)

                    Button {
                        showManifest.toggle()
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: showManifest ? "Hide the Slack app manifest" : "Show the Slack app manifest with these permissions",
                            compact: true
                        )
                    }
                }
            }
            .settingsPanelCard(palette)
            .buttonStyle(.settingsRowAction)
            .disabled(model.busy)

            if showManifest {
                SettingsSlackManifestSection(options: draft)
            }
        }
    }
}
