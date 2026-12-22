import SwiftUI

// RN: SettingsChannelsRouteScreen.tsx:198-298; MobileSlackToolOptIns.tsx:49-155.
struct SettingsLegacySlackSections: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let state: SettingsBotLegacySlackState

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 10) {
                    GoatChannelGlyph(channel: .slack, size: 20, renderingMode: .brand)
                    Text(t("Slack"))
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
                                text: t(statusLabel),
                                tone: config.status == "connected" ? .success : (config.status == "error" ? .danger : .neutral)
                            )
                        }
                        Text(t(SettingsChannelPresentation.access(authMode: config.authMode, runtimeMode: config.runtimeMode)))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                        if let teamID = config.teamID {
                            Text(t("Workspace \(teamID)"))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        if let botUserID = config.botUserID {
                            Text(t("Bot \(botUserID)"))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        SettingsSlackScopeNotice(report: config.scopeReport)
                        if let error = config.lastError, !error.isEmpty {
                            Text(t(SettingsChannelPresentation.slackError(error)))
                                .font(.caption)
                                .foregroundStyle(palette.danger.color)
                        }
                        SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                            Button {
                                Task { await model.run(.legacyTestPing(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: t(activeOp == "ping" ? "Testing..." : "Test ping"), compact: true)
                            }
                            .disabled(model.busy)

                            Button {
                                Task { await model.run(.legacyReconnect(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: t(activeOp == "reconnect" ? "Reconnecting..." : "Reconnect"), compact: true)
                            }
                            .disabled(model.busy)

                            Button {
                                Task { await model.run(.legacyIssueLinkCode(connectionID: config.connectionID)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: t(activeOp == "link" ? "Generating..." : "Generate link code"), compact: true)
                            }
                            .disabled(model.busy)
                        }
                        if let code = model.linkCode(platform: .slack, connectionID: config.connectionID) {
                            SettingsChannelLink(code: code.code, expiresAt: code.expiresAt, url: code.deepLinkURL, platform: .slack, mode: "byob")
                        }
                        Text(t("To change the tokens or disconnect Slack, open the GOAT desktop app on \(computer): Settings › Channels › Slack."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text(t("\(computer): Not set up"))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text(t("Slack tokens are entered in the GOAT desktop app on \(computer): Settings › Channels › Slack. Once Slack is connected, its status, Test ping, Reconnect and link codes work here on the phone."))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                case let .desktopOnly(computer):
                    Text(t("\(computer): Set up in the desktop app"))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .unsupported(computer):
                    Text(t("\(computer): Not available on this computer"))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .checking(computer):
                    Text(t("\(computer): Checking..."))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                case let .error(computer, _):
                    Text(t("\(computer): Couldn't read Slack settings"))
                        .font(.subheadline)
                        .foregroundStyle(palette.danger.color)
                    Button {
                        Task { await model.refresh() }
                    } label: {
                        SettingsOutlinedPillLabel(title: t("Try again"), compact: true)
                    }
                }

                if let error = model.actionError {
                    Text(t(error)).font(.caption).foregroundStyle(palette.danger.color)
                }
                if let feedback = model.actionFeedback {
                    Text(t(feedback)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .settingsPanelCard(palette)
            .buttonStyle(.settingsRowAction)

            if case let .ready(_, config?) = state, config.hasAppToken, config.hasBotToken, !config.linkedUsers.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text(t("Linked accounts"))
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    Text(t(SettingsChannelPresentation.linkedAccounts(config.linkedUsers.count)))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    ForEach(config.linkedUsers) { user in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(user.id)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                Text(t("GOAT account \(user.goatAccountID)"))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            Spacer()
                            Button {
                                Task { await model.run(.legacyUnlinkUser(connectionID: config.connectionID, slackUserID: user.id)) }
                            } label: {
                                SettingsOutlinedPillLabel(title: t("Unlink"), compact: true)
                            }
                            .disabled(model.busy)
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                }
                .settingsPanelCard(palette)
            }

            if case let .ready(_, config?) = state, config.hasAppToken, config.hasBotToken {
                SettingsSlackToolSection(
                    model: model, saved: config.toolOptIns, hasUserToken: config.hasUserToken,
                    isSaving: model.activeLegacyOperation(connectionID: config.connectionID) == "tools"
                ) { .legacySetToolOptIns(connectionID: config.connectionID, toolOptIns: $0) }.id(config.toolOptIns)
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
