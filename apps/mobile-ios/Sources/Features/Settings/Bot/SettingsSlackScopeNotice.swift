import SwiftUI

// RN: MobileSlackParts.tsx:61-84.
struct SettingsSlackScopeNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let report: SettingsSlackScopeReport?
    @State private var showHelp = false
    private let descriptions = [
        "users:read": "People lookup",
        "im:write": "Direct messages",
        "channels:join": "Read channels the bot is not in",
        "chat:write.public": "Post without joining",
        "mpim:read": "Group direct messages",
        "mpim:history": "Group direct messages",
        "team:read": "Workspace name",
    ]

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let report, report.granted != nil {
                if report.missingRequired.isEmpty && report.missingFeature.isEmpty {
                    Text(t("All permissions present."))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else {
                    if !report.missingRequired.isEmpty {
                        Text(t("Required permissions missing: \(report.missingRequired.joined(separator: ", ")). The bot cannot answer."))
                            .font(.caption)
                            .foregroundStyle(palette.warning.color)
                    }
                    if !report.missingFeature.isEmpty {
                        Text(t("Missing permissions for agent tools:"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.warning.color)
                        ForEach(report.missingFeature, id: \.self) { scope in
                            if let description = descriptions[scope] {
                                Text(t("\(scope) · \(description)"))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            } else {
                                Text(scope)
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                    }
                    Button {
                        showHelp.toggle()
                    } label: {
                        Text(t("How to fix"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .underline()
                    }
                    if showHelp {
                        Text(t("Add the scopes under OAuth & Permissions > Bot Token Scopes, or update the app from the manifest shown here. Then reinstall the app to the workspace; Slack asks for approval again."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            } else {
                Text(t("Permissions not checked yet; they show after the connection runs."))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }
}
