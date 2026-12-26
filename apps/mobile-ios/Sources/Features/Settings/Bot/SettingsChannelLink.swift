import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

struct SettingsChannelLink: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    let code: String
    let expiresAt: String
    let url: URL?
    let platform: SettingsBotChannelPlatform
    let mode: String
    @State private var feedback: String?

    private var command: String {
        SettingsChannelPresentation.linkCommand(code: code, platform: platform, mode: mode)
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(t("\(command) · expires \(expiresAt)"))
                .font(.caption.monospaced())
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                #if canImport(UIKit)
                Button {
                    UIPasteboard.general.string = command
                    feedback = "Copied. Paste it in a message to the bot."
                } label: {
                    SettingsPrimaryPillLabel(
                        title: t(SettingsChannelPresentation.copyLinkLabel(command: command)),
                        compact: true
                    )
                }
                .accessibilityLabel(t("Copy the link command"))
                #endif

                if let url, safeTelegramURL(url) {
                    Button {
                        openURL(url) { accepted in
                            if !accepted { feedback = "Couldn't open Telegram on this device." }
                        }
                    } label: {
                        SettingsOutlinedPillLabel(title: t(SettingsChannelPresentation.openTelegramLabel), compact: true)
                    }
                }
            }

            if let feedback {
                Text(t(feedback))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func safeTelegramURL(_ url: URL) -> Bool {
        let scheme = url.scheme?.lowercased()
        return scheme == "tg" || (scheme == "https" && ["t.me", "telegram.me"].contains(url.host?.lowercased() ?? ""))
    }
}
