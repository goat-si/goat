import SwiftUI

// RN: MobileBotChannelsParts.tsx:163-449 (MobileBotChannelConnectionCard).
/// One saved channel connection rendered as a cohesive nested bordered card.
struct SettingsChannelConnectionRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let platform: SettingsBotChannelPlatform
    let connection: SettingsBotChannelConnection

    private var statusText: String {
        connection.status == "disabled" ? "Off" : connection.status.capitalized
    }

    private var statusTone: SettingsBadgePill.Tone {
        switch connection.status.lowercased() {
        case "connected", "online", "ready": .success
        case "error", "failed", "disconnected": .danger
        default: .neutral
        }
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        let busy = model.isBusy(platform: platform, connectionID: connection.id)
        let activeOp = model.activeOperation(platform: platform, connectionID: connection.id)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(connection.name)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    if let scope = connection.externalScopeID, !scope.isEmpty {
                        Text(scope)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                HStack(spacing: 6) {
                    if let mode = connection.mode {
                        SettingsBadgePill(text: t(mode == "oauthManaged" ? "1-Click OAuth" : "BYOB"), tone: .neutral)
                    }
                    SettingsBadgePill(text: t(statusText), tone: statusTone)
                }
            }

            if connection.platform == .slack {
                SettingsSlackScopeNotice(report: connection.scopeReport)
            }

            if let authMode = connection.authMode {
                Text(t(SettingsChannelPresentation.access(authMode: authMode, runtimeMode: connection.runtimeMode)))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let note = SettingsChannelPresentation.attachmentDescription(connection) {
                Text(t(note))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let error = connection.lastError, !error.isEmpty {
                Text(t(SettingsChannelPresentation.errorDescription(error)))
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let warning = connection.remoteRevokeWarning, !warning.isEmpty {
                Text(t(SettingsChannelPresentation.redact(warning)))
                    .font(.caption)
                    .foregroundStyle(palette.warning.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                Button {
                    Task { await model.run(.testPing(platform: platform, connectionID: connection.id)) }
                } label: {
                    SettingsOutlinedPillLabel(title: t(activeOp == "ping" ? "Testing..." : "Test ping"), compact: true)
                }
                .disabled(busy)
                .opacity(busy ? 0.55 : 1)

                Button {
                    Task { await model.run(.reconnect(platform: platform, connectionID: connection.id)) }
                } label: {
                    SettingsOutlinedPillLabel(title: t(activeOp == "reconnect" ? "Reconnecting..." : "Reconnect"), compact: true)
                }
                .disabled(busy)
                .opacity(busy ? 0.55 : 1)

                Button {
                    Task { await model.run(.issueLinkCode(platform: platform, connectionID: connection.id)) }
                } label: {
                    SettingsOutlinedPillLabel(title: t(activeOp == "link" ? "Generating..." : "Make link code"), compact: true)
                }
                .disabled(busy)
                .opacity(busy ? 0.55 : 1)
            }

            if let code = model.linkCode(platform: platform, connectionID: connection.id) {
                SettingsChannelLink(
                    code: code.code,
                    expiresAt: code.expiresAt,
                    url: code.deepLinkURL,
                    platform: platform,
                    mode: connection.mode ?? ""
                )
            }

            VStack(alignment: .leading, spacing: 8) {
                Text(t(SettingsChannelPresentation.linkedAccounts(connection.linkedUsers.count)))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                ForEach(connection.linkedUsers) { user in
                    HStack(alignment: .center, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(user.displayName ?? user.id)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                            Text(t("GOAT account \(user.goatAccountID)"))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Spacer(minLength: 8)
                        Button {
                            Task { await model.run(.unlinkUser(platform: platform, connectionID: connection.id, externalUserID: user.id)) }
                        } label: {
                            SettingsOutlinedPillLabel(title: t("Unlink"), compact: true)
                        }
                        .disabled(busy)
                        .opacity(busy ? 0.55 : 1)
                    }
                }
            }

            if let error = model.actionFailure(platform: platform, connectionID: connection.id) {
                Text(t(error))
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let feedback = model.feedback(platform: platform, connectionID: connection.id) {
                Text(t(feedback))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if platform == .slack, let teamID = connection.externalScopeID, !teamID.isEmpty, let tools = connection.toolOptIns {
                SettingsSlackToolSection(
                    model: model, saved: tools, hasUserToken: connection.hasUserToken, isSaving: activeOp == "tools",
                    connectionID: connection.id, isNested: true
                ) { .setToolOptIns(connectionID: connection.id, teamID: teamID, expected: tools, toolOptIns: $0) }
            }

            if let scope = connection.channelScope {
                SettingsChannelScopeEditor(model: model, connection: connection, saved: scope)
            }

            SettingsChannelBindings(model: model, connection: connection)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        // Preserve button isolation when hosted inside a List (SettingsRowButtonIsolationTests).
        .buttonStyle(.settingsRowAction)
    }
}
