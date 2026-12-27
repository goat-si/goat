import SwiftUI

// RN: MobileSlackParts.tsx:61-84.
struct SettingsSlackScopeNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let report: SettingsSlackScopeReport?
    @State private var showHelp = false
    private var descriptions: [String: String] { [
        "users:read": GoatL10n.sourceText("People lookup", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "im:write": GoatL10n.sourceText("Direct messages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "channels:join": GoatL10n.sourceText("Read channels the bot is not in", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "chat:write.public": GoatL10n.sourceText("Post without joining", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "mpim:read": GoatL10n.sourceText("Group direct messages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "mpim:history": GoatL10n.sourceText("Group direct messages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
        "team:read": GoatL10n.sourceText("Workspace name", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
    ] }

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
                                Text("\(scope) · \(description)")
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
