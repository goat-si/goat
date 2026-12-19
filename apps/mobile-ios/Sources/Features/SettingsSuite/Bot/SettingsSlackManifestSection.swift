import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

// RN: MobileSlackParts.tsx:87-190, MobileSlackToolOptIns.tsx:145-154.
struct SettingsSlackManifestSection: View {
    @Environment(\.openURL) private var openURL
    let options: SettingsSlackToolOptIns
    @State private var preset: SettingsSlackManifest.Preset = .recommended
    @State private var feedback: String?
    private var bundle: SettingsSlackManifest { .init(preset: preset, options: options) }
    var body: some View {
        Section("Create the Slack app") {
            Picker("Preset", selection: $preset) {
                Text("Recommended").tag(SettingsSlackManifest.Preset.recommended)
                Text("Minimal").tag(SettingsSlackManifest.Preset.minimal)
            }
            Text(preset == .recommended ? "Full agent: DMs, mentions, channel messages, files and reactions." : "DMs and mentions only.")
            Button("Create Slack App") {
                openURL(bundle.createURL) { accepted in
                    if !accepted { feedback = "Couldn't open Slack. Copy the YAML and paste it in Slack › Create New App › From a manifest." }
                }
            }
            #if canImport(UIKit)
            Button("Copy Manifest YAML") {
                UIPasteboard.general.string = bundle.yaml
                feedback = "Copied the manifest YAML."
            }
            #endif
            if let feedback { Text(feedback) }
            Text("1. Create Slack App opens Slack with this manifest. Pick a workspace and choose Create.")
            Text("2. Choose Install to Workspace, then copy the Bot User OAuth Token (xoxb-) from OAuth & Permissions.")
            Text("3. In Basic Information › App-Level Tokens, make a token with connections:write and copy it (xapp-).")
            Text("4. Paste both tokens into the GOAT desktop app (Settings › Channels › Slack) and connect.")
            Text("5. Make a link code and DM the bot “link CODE”.")
            if bundle.createURL.absoluteString.count > 8_000 {
                Text("This link is long and may open without the manifest. Use Copy Manifest YAML instead.")
            }
        }
    }
}
