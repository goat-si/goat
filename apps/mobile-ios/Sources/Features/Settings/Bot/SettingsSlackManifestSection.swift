import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

// RN: MobileSlackParts.tsx:87-190, MobileSlackToolOptIns.tsx:145-154.
struct SettingsSlackManifestSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    let options: SettingsSlackToolOptIns
    @State private var preset: SettingsSlackManifest.Preset = .recommended
    @State private var feedback: String?

    private var bundle: SettingsSlackManifest { .init(preset: preset, options: options) }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(t("Create the Slack app"))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                Button {
                    preset = .recommended
                } label: {
                    SettingsOutlinedPillLabel(title: t("Recommended"), selected: preset == .recommended, compact: true)
                }
                .buttonStyle(.plain)

                Button {
                    preset = .minimal
                } label: {
                    SettingsOutlinedPillLabel(title: t("Minimal"), selected: preset == .minimal, compact: true)
                }
                .buttonStyle(.plain)
            }

            Text(t(preset == .recommended ? "Full agent: DMs, mentions, channel messages, files and reactions." : "DMs and mentions only."))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                Button {
                    openURL(bundle.createURL) { accepted in
                        if !accepted {
                            feedback = "Couldn't open Slack. Copy the YAML and paste it in Slack › Create New App › From a manifest."
                        }
                    }
                } label: {
                    SettingsPrimaryPillLabel(title: t("Create Slack App ↗"), compact: true)
                }
                .buttonStyle(.plain)

                #if canImport(UIKit)
                Button {
                    UIPasteboard.general.string = bundle.yaml
                    feedback = "Copied the manifest YAML."
                } label: {
                    SettingsOutlinedPillLabel(title: t("Copy Manifest YAML"), compact: true)
                }
                .buttonStyle(.plain)
                #endif
            }

            if let feedback {
                Text(t(feedback))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            VStack(alignment: .leading, spacing: 6) {
                Text(t("1. Create Slack App opens Slack with this manifest. Pick a workspace and choose Create."))
                Text(t("2. Choose Install to Workspace, then copy the Bot User OAuth Token (xoxb-) from OAuth & Permissions."))
                Text(t("3. In Basic Information › App-Level Tokens, make a token with connections:write and copy it (xapp-)."))
                Text(t("4. Paste both tokens into the GOAT desktop app (Settings › Channels › Slack) and connect."))
                Text(t("5. Make a link code and DM the bot “link CODE”."))
            }
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)

            if bundle.createURL.absoluteString.count > 8_000 {
                Text(t("This link is long and may open without the manifest. Use Copy Manifest YAML instead."))
                    .font(.caption)
                    .foregroundStyle(palette.warning.color)
            }
        }
        .settingsPanelCard(palette)
    }
}
