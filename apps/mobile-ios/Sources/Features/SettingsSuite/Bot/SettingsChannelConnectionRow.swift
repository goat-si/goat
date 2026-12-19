import SwiftUI

// RN: MobileBotChannelsParts.tsx:163-449 (MobileBotChannelConnectionCard).
/// One saved channel connection. The whole card is one List row.
struct SettingsChannelConnectionRow: View {
    @Bindable var model: SettingsBotChannelsModel
    let platform: SettingsBotChannelPlatform
    let connection: SettingsBotChannelConnection
    var body: some View {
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
            Text(SettingsChannelPresentation.linkedAccounts(connection.linkedUsers.count)).font(.footnote)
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
        // The card is one List row with many actions. A default-styled button makes the whole row its hit
        // area, so one tap would run every action in the card (pass-10 P10T2-06).
        .buttonStyle(.settingsRowAction)
    }
}
