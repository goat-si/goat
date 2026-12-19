import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

struct SettingsChannelLink: View {
    @Environment(\.openURL) private var openURL
    let code: String
    let expiresAt: String
    let url: URL?
    let platform: SettingsBotChannelPlatform
    let mode: String
    @State private var feedback: String?
    private var command: String { SettingsChannelPresentation.linkCommand(code: code, platform: platform, mode: mode) }
    var body: some View {
        Text("Send the link command below to your bot to link this account.")
        Text(command).textSelection(.enabled)
        Text("Expires: \(expiresAt)").font(.footnote)
        #if canImport(UIKit)
        Button(SettingsChannelPresentation.copyLinkLabel(command: command)) {
            UIPasteboard.general.string = command
            feedback = "Copied the link command."
        }
        .accessibilityLabel("Copy the link command")
        #endif
        if let url, safeTelegramURL(url) {
            Button(SettingsChannelPresentation.openTelegramLabel) {
                openURL(url) { accepted in if !accepted { feedback = "Couldn't open Telegram on this device." } }
            }
        }
        if let feedback { Text(feedback) }
    }
    private func safeTelegramURL(_ url: URL) -> Bool {
        let scheme = url.scheme?.lowercased()
        return scheme == "tg" || (scheme == "https" && ["t.me", "telegram.me"].contains(url.host?.lowercased() ?? ""))
    }
}
